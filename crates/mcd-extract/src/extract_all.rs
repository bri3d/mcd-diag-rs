//! High-level "extract everything" orchestration. Shared by the
//! `mcd-extract` CLI (`crates/mcd-cli`) and the packager GUI.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use rayon::prelude::*;
use serde_json::{json, Map, Value as J};

use mcd_schema::{LogicalLink, Protocol, RoutingTable};

use crate::{
    apply_translated_names, extract_basic_settings, extract_doip_tester, extract_dtcs,
    extract_freezeframes, extract_logical_links, extract_output_tests, extract_patterns,
    extract_routing, extract_services, extract_table_section, plan_base_variant,
    protocol_layer_data, Project, RoutingEntry, SectionFile, Translations, VariantJob, ADAPTATIONS,
    CODING, MWB,
};

/// One platform ready to extract: its name, its project directory, and the
/// diagnosable base variants found in it (pool id + protocol).
type PlatformJob = (String, PathBuf, Vec<(String, Protocol)>);

/// Section directories in the order they appear in the run report / `index.json`.
const OPT_SECTIONS: &[&str] = &[
    "PIDs",
    "Adapts",
    "Coding",
    "FreezeFrame",
    "Patterns",
    "BasicSettings",
    "OutputTests",
    "Services",
];

/// Options for [`run_extract`].
#[derive(Debug, Clone)]
pub struct ExtractOptions {
    /// MCD input: a single platform directory, or a root containing several.
    pub input: PathBuf,
    /// Output directory for the generated JSON tree.
    pub out: PathBuf,
    /// Optional `TRANSLATEDTEXT.csv` for DTC long names.
    pub translations: Option<PathBuf>,
    /// Restrict to a single named platform (e.g. `VW37X`).
    pub platform: Option<String>,
    /// Emit compact JSON instead of pretty-printed.
    pub compact: bool,
}

/// Summary of a completed extract run.
#[derive(Debug, Default, Clone)]
pub struct ExtractStats {
    pub platforms: usize,
    pub base_variants: usize,
    pub variant_jobs: usize,
    pub section_files: usize,
    pub routing_files: usize,
    pub error_count: usize,
    pub elapsed_secs: f64,
}

/// Phases the GUI surfaces in its status bar.
#[derive(Debug, Clone, Copy)]
pub enum ExtractPhase {
    DiscoveringPlatforms,
    LoadingTranslations,
    OpeningProjects,
    PlanningJobs,
    Extracting,
    WritingIndex,
}

/// Progress callback for [`run_extract`].
///
/// `phase` advances through the run; during [`ExtractPhase::Extracting`],
/// `(done, total)` tracks variant-job completion. In all other phases `done`
/// is the count completed so far in the current phase and `total` is the
/// expected total (or `0` if not yet known).
pub type ProgressFn<'a> = &'a (dyn Fn(ExtractPhase, u64, u64) + Send + Sync);

/// Run the full extract pipeline. Returns the run summary on success.
///
/// All errors (including per-job ones) are reported via the returned
/// `error_count` plus an `errors` log. Hard failures — bad input dir,
/// translations file missing — propagate as `Err`.
pub fn run_extract(
    opts: &ExtractOptions,
    progress: Option<ProgressFn<'_>>,
) -> Result<(ExtractStats, Vec<String>), Box<dyn Error + Send + Sync>> {
    let start = Instant::now();
    let report = |phase: ExtractPhase, done: u64, total: u64| {
        if let Some(cb) = progress {
            cb(phase, done, total);
        }
    };

    report(ExtractPhase::DiscoveringPlatforms, 0, 0);
    let discovered = discover_platforms(&opts.input, opts.platform.as_deref())?;
    report(
        ExtractPhase::DiscoveringPlatforms,
        discovered.len() as u64,
        discovered.len() as u64,
    );

    // Enumerate the diagnosable (UDS + KWP2000-on-TP2.0) base variants per
    // platform, and drop platforms that have none. KWP/K-Line/OBD-CAN-ISO-only
    // legacy platforms with neither are skipped.
    let platforms: Vec<PlatformJob> = discovered
        .into_iter()
        .map(|(name, dir)| bv_pool_ids(&dir).map(|ids| (name, dir, ids)))
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|e| format!("enumerate base variants: {e}"))?
        .into_iter()
        .filter(|(name, _, ids)| {
            if ids.is_empty() {
                tracing::info!("skipping platform with no diagnosable base variants: {name}");
                false
            } else {
                true
            }
        })
        .collect();
    if platforms.is_empty() {
        return Err("no platforms with diagnosable base variants under input".into());
    }
    let plat_names: Vec<String> = platforms.iter().map(|(n, _, _)| n.clone()).collect();

    report(ExtractPhase::LoadingTranslations, 0, 0);
    let translations = match opts.translations.as_deref() {
        Some(path) => Translations::load_csv(path)
            .map_err(|e| format!("load translations {}: {e}", path.display()))?,
        None => Translations::empty(),
    };

    report(ExtractPhase::OpeningProjects, 0, plat_names.len() as u64);
    let projects: Vec<Project> = platforms
        .par_iter()
        .map(|(_, dir, _)| Project::open(dir))
        .collect::<crate::Result<_>>()
        .map_err(|e| format!("open project pools: {e}"))?;
    let protocols: Vec<Vec<mcd_objects::Value>> = projects
        .par_iter()
        .map(protocol_layer_data)
        .collect::<crate::Result<_>>()
        .map_err(|e| format!("load protocol layer data: {e}"))?;
    report(
        ExtractPhase::OpeningProjects,
        plat_names.len() as u64,
        plat_names.len() as u64,
    );

    // Flat `(platform index, base-variant pool id, protocol)` list.
    let bv_list: Vec<(usize, String, Protocol)> = platforms
        .iter()
        .enumerate()
        .flat_map(|(i, (_, _, ids))| ids.iter().cloned().map(move |(id, proto)| (i, id, proto)))
        .collect();

    fs::create_dir_all(&opts.out)
        .map_err(|e| format!("create output dir {}: {e}", opts.out.display()))?;

    // ── Routing — per BV, aggregated to one routing.json per platform.
    let mut routing_errors: Vec<String> = Vec::new();
    // Platform-wide, so read once rather than per base variant.
    let doip_testers: Vec<Option<u16>> = projects.par_iter().map(extract_doip_tester).collect();
    let routing: Vec<(usize, RoutingEntry)> = bv_list
        .par_iter()
        .filter_map(|(i, pool_id, proto)| {
            match extract_routing(&projects[*i], pool_id, *proto, doip_testers[*i]) {
                Ok(entry) => Some(Ok((*i, entry))),
                Err(e) => Some(Err(format!("{}/{pool_id}: routing: {e}", plat_names[*i]))),
            }
        })
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|r| r.map_err(|e| routing_errors.push(e)).ok())
        .collect();
    // Logical links are per platform, not per BV — the join key from a gateway
    // installation-list node to a base variant (see the `Routing/` docs).
    let links: Vec<BTreeMap<String, LogicalLink>> = projects
        .par_iter()
        .map(|p| extract_logical_links(p, &translations))
        .collect::<Vec<_>>()
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            r.unwrap_or_else(|e| {
                routing_errors.push(format!("{}: logical links: {e}", plat_names[i]));
                BTreeMap::new()
            })
        })
        .collect();
    write_routing(&opts.out, &plat_names, routing, links)
        .map_err(|e| format!("write routing.json: {e}"))?;

    // ── Plan — enumerate every variant job.
    report(ExtractPhase::PlanningJobs, 0, bv_list.len() as u64);
    let mut plan_errors: Vec<String> = Vec::new();
    // Section jobs run for UDS base variants only — KWP/TP2.0 base variants are
    // transport stubs (empty `diag_com_refs`), so they contribute routing only;
    // the GUI sources their diagnostic catalog from the UDS sibling at runtime.
    let jobs: Vec<(usize, VariantJob)> = bv_list
        .par_iter()
        .filter(|(_, _, proto)| *proto == Protocol::Uds)
        .map(
            |(i, pool_id, _)| match plan_base_variant(&projects[*i], pool_id) {
                Ok(vs) => Ok(vs.into_iter().map(|v| (*i, v)).collect::<Vec<_>>()),
                Err(e) => Err(format!("{}/{pool_id}: plan: {e}", plat_names[*i])),
            },
        )
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|r| match r {
            Ok(v) => Some(v),
            Err(e) => {
                plan_errors.push(e);
                None
            }
        })
        .flatten()
        .collect();
    report(
        ExtractPhase::PlanningJobs,
        bv_list.len() as u64,
        bv_list.len() as u64,
    );

    // ── Extract — fully parallel, lock-free.
    let total_jobs = jobs.len() as u64;
    report(ExtractPhase::Extracting, 0, total_jobs);
    let done = AtomicU64::new(0);
    let mut results: Vec<JobResult> = jobs
        .par_iter()
        .map(|(plat_idx, job)| {
            let r = extract_one_job(
                &opts.out,
                *plat_idx,
                &plat_names[*plat_idx],
                &projects[*plat_idx],
                &protocols[*plat_idx],
                job,
                &translations,
                opts.compact,
            );
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            // Cheap rate-limit: report ~once per 1% (min 25 jobs).
            let step = (total_jobs / 100).max(25);
            if n.is_multiple_of(step) || n == total_jobs {
                report(ExtractPhase::Extracting, n, total_jobs);
            }
            r
        })
        .collect();

    // ── index.json manifest.
    report(ExtractPhase::WritingIndex, 0, 1);
    results.sort_by(|a, b| {
        (a.plat_idx, &a.bv_name, !a.is_base, &a.variant_name).cmp(&(
            b.plat_idx,
            &b.bv_name,
            !b.is_base,
            &b.variant_name,
        ))
    });
    let index = build_index(&results);
    let index_bytes = serde_json::to_vec_pretty(&index)?;
    fs::write(opts.out.join("index.json"), index_bytes)
        .map_err(|e| format!("write index.json: {e}"))?;
    report(ExtractPhase::WritingIndex, 1, 1);

    // ── Tally.
    let mut per_section: BTreeMap<&str, usize> = BTreeMap::new();
    let mut job_errors: Vec<String> = Vec::new();
    for r in &results {
        for (dir, _) in &r.files {
            *per_section.entry(dir.as_str()).or_default() += 1;
        }
        job_errors.extend(r.errors.iter().cloned());
    }
    let total_files: usize = per_section.values().sum();
    let elapsed_secs = start.elapsed().as_secs_f64();

    let mut all_errors: Vec<String> = Vec::new();
    all_errors.extend(plan_errors);
    all_errors.extend(routing_errors);
    all_errors.extend(job_errors);

    let stats = ExtractStats {
        platforms: plat_names.len(),
        base_variants: bv_list.len(),
        variant_jobs: results.len(),
        section_files: total_files,
        routing_files: plat_names.len(),
        error_count: all_errors.len(),
        elapsed_secs,
    };
    // Section count report goes to tracing for CLI consumers.
    tracing::info!(?stats, "extract complete");
    for &section in OPT_SECTIONS {
        tracing::info!(
            "  {section:<14} {}",
            per_section.get(section).copied().unwrap_or(0)
        );
    }
    tracing::info!(
        "  {:<14} {}",
        "DTCs",
        per_section.get("DTCs").copied().unwrap_or(0)
    );
    tracing::info!("  {:<14} {}", "Routing", plat_names.len());

    Ok((stats, all_errors))
}

/// One completed extraction job — the result of one ECU variant.
struct JobResult {
    plat_idx: usize,
    plat: String,
    bv_name: String,
    variant_name: String,
    is_base: bool,
    files: Vec<(String, String)>,
    errors: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
fn extract_one_job(
    out: &Path,
    plat_idx: usize,
    plat: &str,
    project: &Project,
    protocol: &[mcd_objects::Value],
    job: &VariantJob,
    translations: &Translations,
    compact: bool,
) -> JobResult {
    let mut errors: Vec<String> = Vec::new();
    let mut produced: Vec<(&'static str, SectionFile)> = Vec::new();

    let opt_runs: [(&'static str, crate::Result<Option<SectionFile>>); 8] = [
        ("PIDs", extract_table_section(project, protocol, job, MWB)),
        (
            "Adapts",
            extract_table_section(project, protocol, job, ADAPTATIONS),
        ),
        (
            "Coding",
            extract_table_section(project, protocol, job, CODING),
        ),
        ("FreezeFrame", extract_freezeframes(project, protocol, job)),
        ("Patterns", extract_patterns(project, job)),
        (
            "BasicSettings",
            extract_basic_settings(project, protocol, job),
        ),
        ("OutputTests", extract_output_tests(project, protocol, job)),
        ("Services", extract_services(project, protocol, job)),
    ];
    for (dir, result) in opt_runs {
        match result {
            Ok(Some(file)) => produced.push((dir, file)),
            Ok(None) => {}
            Err(e) => errors.push(format!("{plat}/{}/{dir}: {e}", job.variant_name)),
        }
    }

    match extract_dtcs(project, job, translations) {
        Ok(files) => produced.extend(files.into_iter().map(|f| ("DTCs", f))),
        Err(e) => errors.push(format!("{plat}/{}/DTCs: {e}", job.variant_name)),
    }

    // Stamp `translated_name` beside every `long_name_id` in one pass, so
    // consumers see ODIS names instead of MCD engineering identifiers.
    for (_, file) in &mut produced {
        apply_translated_names(&mut file.content, translations);
    }

    let mut files: Vec<(String, String)> = Vec::with_capacity(produced.len());
    for (dir, file) in &produced {
        let rel = format!("{dir}/{plat}/{}/{}.json", job.bv_name, file.name);
        // The builders emit JSON by hand; this is what holds them to the
        // shared schema `mcd-db` reads back. Report and skip — a section that
        // does not match must not reach the tree.
        if let Err(e) = verify_schema(dir, &file.name, &file.content) {
            errors.push(format!("{rel}: {e}"));
            continue;
        }
        let abs = out.join(&rel);
        if let Some(parent) = abs.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                errors.push(format!("{rel}: create dir: {e}"));
                continue;
            }
        }
        let bytes = if compact {
            serde_json::to_vec(&file.content)
        } else {
            serde_json::to_vec_pretty(&file.content)
        };
        match bytes {
            Ok(bytes) => match fs::write(&abs, bytes) {
                Ok(()) => files.push((dir.to_string(), rel)),
                Err(e) => errors.push(format!("{rel}: write: {e}")),
            },
            Err(e) => errors.push(format!("{rel}: serialize: {e}")),
        }
    }

    JobResult {
        plat_idx,
        plat: plat.to_string(),
        bv_name: job.bv_name.clone(),
        variant_name: job.variant_name.clone(),
        is_base: job.is_base,
        files,
        errors,
    }
}

/// Deserialise a built section file into the `mcd-schema` type `mcd-db` will
/// read it back as. Sections with no schema type (nothing today) pass.
fn verify_schema(section: &str, stem: &str, value: &serde_json::Value) -> Result<(), String> {
    macro_rules! check {
        ($t:ty) => {
            <$t as serde::Deserialize>::deserialize(value)
                .map(|_| ())
                .map_err(|e| format!("does not match its {} schema: {e}", stringify!($t)))
        };
    }
    mcd_schema::dispatch_section!(section, stem, check, Ok(()))
}

fn write_routing(
    out: &Path,
    plat_names: &[String],
    routing: Vec<(usize, RoutingEntry)>,
    mut links: Vec<BTreeMap<String, LogicalLink>>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut by_plat: Vec<Vec<RoutingEntry>> = (0..plat_names.len()).map(|_| Vec::new()).collect();
    for (idx, entry) in routing {
        by_plat[idx].push(entry);
    }
    for (idx, plat) in plat_names.iter().enumerate() {
        let entries = std::mem::take(&mut by_plat[idx]);
        // `BTreeMap` keeps the BV order deterministic (sorted by name).
        let addresses = entries
            .into_iter()
            .map(|e| (e.bv_name, e.addresses))
            .collect();
        let links = std::mem::take(&mut links[idx]);
        let table = RoutingTable {
            platform: plat.clone(),
            addresses,
            links,
        };
        let dir = out.join("Routing").join(plat);
        fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        fs::write(dir.join("routing.json"), serde_json::to_vec_pretty(&table)?)?;
    }
    Ok(())
}

fn build_index(results: &[JobResult]) -> J {
    let mut platforms: Vec<J> = Vec::new();
    let mut i = 0;
    while i < results.len() {
        let plat = &results[i].plat;
        let plat_idx = results[i].plat_idx;
        let mut base_variants: Vec<J> = Vec::new();
        while i < results.len() && results[i].plat_idx == plat_idx {
            let bv = results[i].bv_name.clone();
            let mut variants: Vec<J> = Vec::new();
            while i < results.len() && results[i].plat_idx == plat_idx && results[i].bv_name == bv {
                let r = &results[i];
                let mut sections = Map::new();
                for (dir, rel) in &r.files {
                    sections
                        .entry(dir.clone())
                        .or_insert_with(|| J::Array(Vec::new()))
                        .as_array_mut()
                        .unwrap()
                        .push(J::String(rel.clone()));
                }
                variants.push(json!({
                    "name": r.variant_name,
                    "is_base": r.is_base,
                    "files": sections,
                }));
                i += 1;
            }
            base_variants.push(json!({ "name": bv, "variants": variants }));
        }
        platforms.push(json!({
            "name": plat,
            "routing": format!("Routing/{plat}/routing.json"),
            "base_variants": base_variants,
        }));
    }
    json!({
        "tool": format!("mcd-extract {}", env!("CARGO_PKG_VERSION")),
        "platforms": platforms,
    })
}

// ──────────────────────────────── path helpers ───────────────────────────────

/// A platform directory carries the `rt_index.xml` pool catalog.
fn is_platform_dir(dir: &Path) -> bool {
    dir.join("rt_index.xml").is_file()
}

/// Resolve the platforms to extract from `input`.
fn discover_platforms(
    input: &Path,
    filter: Option<&str>,
) -> Result<Vec<(String, PathBuf)>, Box<dyn Error + Send + Sync>> {
    if !input.is_dir() {
        return Err(format!("input is not a directory: {}", input.display()).into());
    }
    if is_platform_dir(input) {
        let name = dir_name(input);
        if filter.is_some_and(|f| f != name) {
            return Err(format!(
                "--platform {} does not match the input platform {name}",
                filter.unwrap()
            )
            .into());
        }
        return Ok(vec![(name, input.to_path_buf())]);
    }

    let mut platforms: Vec<(String, PathBuf)> = fs::read_dir(input)
        .map_err(|e| format!("read input root {}: {e}", input.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && is_platform_dir(p))
        .map(|p| (dir_name(&p), p))
        .filter(|(name, _)| filter.is_none_or(|f| f == name))
        .collect();
    platforms.sort();
    if platforms.is_empty() {
        return Err(match filter {
            Some(f) => format!("no platform directory named {f} under {}", input.display()),
            None => format!(
                "no MCD platform directories found under {}",
                input.display()
            ),
        }
        .into());
    }
    Ok(platforms)
}

/// Enumerate the platform's diagnosable base-variant pool IDs and their
/// protocol.
///
/// Pool stems carry the protocol as a suffix: `UDS.bv` (e.g.
/// `0.0.0@BV_EnginContrModul1UDS.bv`) and `KWP2000CAN20.bv` (VW TP2.0). Other
/// legacy suffixes (`KWP2000KLINE.bv`, `KWP1281KLINE.bv`, `OBDCANISO.bv`,
/// `KLine.bv`) use transports the diagnostics runtime can't speak, so they're
/// skipped.
fn bv_pool_ids(dir: &Path) -> std::io::Result<Vec<(String, Protocol)>> {
    let mut ids: Vec<(String, Protocol)> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".bv.db"))
        })
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .filter_map(|stem| {
            if stem.ends_with("UDS.bv") {
                Some((stem, Protocol::Uds))
            } else if stem.ends_with("KWP2000CAN20.bv") {
                Some((stem, Protocol::Kwp2000Tp20))
            } else {
                None
            }
        })
        .collect();
    ids.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(ids)
}

fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}
