//! High-level "extract everything" orchestration. Shared by the
//! `mcd-extract` CLI (`crates/mcd-cli`) and the packager GUI.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use rayon::prelude::*;
use serde_json::{json, Map, Value as J};

use mcd_objects::Value;
use mcd_schema::{LogicalLink, Protocol, RoutingTable};

use crate::error::{ExtractError, Result};
use crate::{
    apply_translated_names, extract_basic_settings, extract_doip_tester, extract_dtcs,
    extract_freezeframes, extract_logical_links, extract_output_tests, extract_patterns,
    extract_routing, extract_services, extract_table_section, plan_base_variant,
    protocol_layer_data, Project, RoutingEntry, SectionFile, Translations, VariantJob, ADAPTATIONS,
    CODING, MWB,
};

/// One platform ready to extract.
struct Platform {
    name: String,
    dir: PathBuf,
    /// Diagnosable base variants: pool id + protocol.
    bvs: Vec<(String, Protocol)>,
}

/// A per-variant section builder yielding at most one file.
type SectionFn = fn(&Project, &[&Value], &VariantJob) -> Result<Option<SectionFile>>;

/// The single-file sections, in the order they appear in the run report.
/// DTCs (several files per variant) and Routing (per platform) are separate.
const SECTIONS: [(&str, SectionFn); 8] = [
    ("PIDs", |p, l, j| extract_table_section(p, l, j, MWB)),
    ("Adapts", |p, l, j| {
        extract_table_section(p, l, j, ADAPTATIONS)
    }),
    ("Coding", |p, l, j| extract_table_section(p, l, j, CODING)),
    ("FreezeFrame", extract_freezeframes),
    ("Patterns", |p, _, j| extract_patterns(p, j)),
    ("BasicSettings", extract_basic_settings),
    ("OutputTests", extract_output_tests),
    ("Services", extract_services),
];

/// Options for [`run_extract`].
#[derive(Debug, Clone)]
pub struct ExtractOptions {
    /// MCD input: a single platform directory, or a root containing several.
    pub input: PathBuf,
    /// Output directory for the generated JSON tree.
    pub out: PathBuf,
    /// Optional `TRANSLATEDTEXT.csv`; resolves every `long_name_id` to its ODIS text.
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
/// Per-job failures are reported via the returned `error_count` plus an
/// `errors` log. Hard failures — bad input dir, translations file missing —
/// propagate as `Err`.
pub fn run_extract(
    opts: &ExtractOptions,
    progress: Option<ProgressFn<'_>>,
) -> Result<(ExtractStats, Vec<String>)> {
    let start = Instant::now();
    let report = |phase: ExtractPhase, done: u64, total: u64| {
        if let Some(cb) = progress {
            cb(phase, done, total);
        }
    };

    report(ExtractPhase::DiscoveringPlatforms, 0, 0);
    let discovered = discover_platforms(&opts.input, opts.platform.as_deref())?;
    let n = discovered.len() as u64;
    report(ExtractPhase::DiscoveringPlatforms, n, n);

    // Platforms with no diagnosable (UDS or KWP2000-on-TP2.0) base variant —
    // KWP/K-Line/OBD-CAN-ISO-only legacy ones — are skipped.
    let platforms: Vec<Platform> = discovered
        .into_iter()
        .map(|(name, dir)| {
            let bvs = bv_pool_ids(&dir)
                .map_err(|e| ExtractError::input(format!("enumerate base variants: {e}")))?;
            Ok(Platform { name, dir, bvs })
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|p| {
            if p.bvs.is_empty() {
                tracing::info!(
                    "skipping platform with no diagnosable base variants: {}",
                    p.name
                );
            }
            !p.bvs.is_empty()
        })
        .collect();
    if platforms.is_empty() {
        return Err(ExtractError::input(
            "no platforms with diagnosable base variants under input",
        ));
    }
    let n = platforms.len() as u64;

    report(ExtractPhase::LoadingTranslations, 0, 0);
    let translations = match opts.translations.as_deref() {
        Some(path) => Translations::load_csv(path).map_err(|e| {
            ExtractError::input(format!("load translations {}: {e}", path.display()))
        })?,
        None => Translations::empty(),
    };

    report(ExtractPhase::OpeningProjects, 0, n);
    let projects: Vec<Project> = platforms
        .par_iter()
        .map(|p| Project::open(&p.dir))
        .collect::<Result<_>>()?;
    let protocols: Vec<Vec<Value>> = projects
        .par_iter()
        .map(protocol_layer_data)
        .collect::<Result<_>>()?;
    report(ExtractPhase::OpeningProjects, n, n);

    // Flat `(platform index, base-variant pool id, protocol)` list.
    let bv_list: Vec<(usize, &str, Protocol)> = platforms
        .iter()
        .enumerate()
        .flat_map(|(i, p)| {
            p.bvs
                .iter()
                .map(move |(id, proto)| (i, id.as_str(), *proto))
        })
        .collect();

    fs::create_dir_all(&opts.out).map_err(|e| ExtractError::Io {
        path: opts.out.clone(),
        source: e,
    })?;

    let mut errors: Vec<String> = Vec::new();

    // ── Routing — per BV, aggregated to one routing.json per platform.
    // The DoIP tester address is platform-wide, so read once.
    let doip_testers: Vec<Option<u16>> = projects.par_iter().map(extract_doip_tester).collect();
    let routing = bv_list
        .par_iter()
        .map(|&(i, pool_id, proto)| {
            extract_routing(&projects[i], pool_id, proto, doip_testers[i])
                .map(|entry| (i, entry))
                .map_err(|e| format!("{}/{pool_id}: routing: {e}", platforms[i].name))
        })
        .collect();
    let routing = split_errors(routing, &mut errors);
    // Logical links are per platform — the join key from a gateway
    // installation-list node to a base variant.
    let links = projects
        .par_iter()
        .enumerate()
        .map(|(i, p)| {
            extract_logical_links(p, &translations)
                .map_err(|e| format!("{}: logical links: {e}", platforms[i].name))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|r| {
            r.unwrap_or_else(|e| {
                errors.push(e);
                BTreeMap::new()
            })
        })
        .collect();
    write_routing(&opts.out, &platforms, routing, links)?;

    // ── Plan — every variant job of every UDS base variant. KWP/TP2.0 base
    // variants are transport stubs (empty `diag_com_refs`): routing only.
    report(ExtractPhase::PlanningJobs, 0, bv_list.len() as u64);
    let planned = bv_list
        .par_iter()
        .filter(|(_, _, proto)| *proto == Protocol::Uds)
        .map(|&(i, pool_id, _)| {
            plan_base_variant(&projects[i], pool_id)
                .map(|jobs| jobs.into_iter().map(|j| (i, j)).collect::<Vec<_>>())
                .map_err(|e| format!("{}/{pool_id}: plan: {e}", platforms[i].name))
        })
        .collect();
    let jobs: Vec<(usize, VariantJob)> = split_errors(planned, &mut errors)
        .into_iter()
        .flatten()
        .collect();
    let n = bv_list.len() as u64;
    report(ExtractPhase::PlanningJobs, n, n);

    // ── Extract — fully parallel, lock-free.
    let ctxs: Vec<JobCtx<'_>> = platforms
        .iter()
        .enumerate()
        .map(|(i, p)| JobCtx {
            out: &opts.out,
            plat_idx: i,
            plat: &p.name,
            project: &projects[i],
            protocol: &protocols[i],
            translations: &translations,
            compact: opts.compact,
        })
        .collect();
    let total_jobs = jobs.len() as u64;
    report(ExtractPhase::Extracting, 0, total_jobs);
    let done = AtomicU64::new(0);
    // Report about once per 1% (at least every 25 jobs).
    let step = (total_jobs / 100).max(25);
    let mut results: Vec<JobResult> = jobs
        .par_iter()
        .map(|(plat_idx, job)| {
            let r = extract_one_job(&ctxs[*plat_idx], job);
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            if n.is_multiple_of(step) || n == total_jobs {
                report(ExtractPhase::Extracting, n, total_jobs);
            }
            r
        })
        .collect();

    // ── index.json manifest.
    report(ExtractPhase::WritingIndex, 0, 1);
    results.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
    let index = build_index(&results);
    fs::write(
        opts.out.join("index.json"),
        serde_json::to_vec_pretty(&index)?,
    )
    .map_err(|e| ExtractError::Io {
        path: opts.out.join("index.json"),
        source: e,
    })?;
    report(ExtractPhase::WritingIndex, 1, 1);

    // ── Tally.
    let mut per_section: BTreeMap<&str, usize> = BTreeMap::new();
    for r in &results {
        for (dir, _) in &r.files {
            *per_section.entry(dir.as_str()).or_default() += 1;
        }
        errors.extend(r.errors.iter().cloned());
    }
    let stats = ExtractStats {
        platforms: platforms.len(),
        base_variants: bv_list.len(),
        variant_jobs: results.len(),
        section_files: per_section.values().sum(),
        routing_files: platforms.len(),
        error_count: errors.len(),
        elapsed_secs: start.elapsed().as_secs_f64(),
    };
    tracing::info!(?stats, "extract complete");
    let count = |section: &str| per_section.get(section).copied().unwrap_or(0);
    for (section, _) in SECTIONS {
        tracing::info!("  {section:<14} {}", count(section));
    }
    tracing::info!("  {:<14} {}", "DTCs", count("DTCs"));
    tracing::info!("  {:<14} {}", "Routing", platforms.len());

    Ok((stats, errors))
}

/// The `Ok` items of a parallel run, its `Err` messages appended to `errors`.
fn split_errors<T>(
    results: Vec<std::result::Result<T, String>>,
    errors: &mut Vec<String>,
) -> Vec<T> {
    results
        .into_iter()
        .filter_map(|r| r.map_err(|e| errors.push(e)).ok())
        .collect()
}

/// Everything a variant job needs that is per platform or per run.
struct JobCtx<'a> {
    out: &'a Path,
    plat_idx: usize,
    plat: &'a str,
    project: &'a Project,
    protocol: &'a [Value],
    translations: &'a Translations,
    compact: bool,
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

impl JobResult {
    /// Platform, base variant, base job first, then variants by name.
    fn sort_key(&self) -> (usize, &str, bool, &str) {
        (
            self.plat_idx,
            &self.bv_name,
            !self.is_base,
            &self.variant_name,
        )
    }
}

fn extract_one_job(ctx: &JobCtx<'_>, job: &VariantJob) -> JobResult {
    let JobCtx {
        out,
        plat_idx,
        plat,
        project,
        protocol,
        translations,
        compact,
    } = *ctx;
    let mut errors: Vec<String> = Vec::new();
    let mut produced: Vec<(&'static str, SectionFile)> = Vec::new();
    let layers = job.layers(protocol);

    for (dir, build) in SECTIONS {
        match build(project, &layers, job) {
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
        match write_json(&out.join(&rel), &file.content, compact) {
            Ok(()) => files.push((dir.to_string(), rel)),
            Err(e) => errors.push(format!("{rel}: {e}")),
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

/// Serialise one section file, creating its directory.
fn write_json(abs: &Path, content: &J, compact: bool) -> std::result::Result<(), String> {
    if let Some(parent) = abs.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir: {e}"))?;
    }
    let bytes = if compact {
        serde_json::to_vec(content)
    } else {
        serde_json::to_vec_pretty(content)
    }
    .map_err(|e| format!("serialize: {e}"))?;
    fs::write(abs, bytes).map_err(|e| format!("write: {e}"))
}

/// Deserialise a built section file into the `mcd-schema` type `mcd-db` will
/// read it back as. Sections with no schema type (nothing today) pass.
fn verify_schema(section: &str, stem: &str, value: &J) -> std::result::Result<(), String> {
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
    platforms: &[Platform],
    routing: Vec<(usize, RoutingEntry)>,
    links: Vec<BTreeMap<String, LogicalLink>>,
) -> Result<()> {
    let mut by_plat: Vec<Vec<RoutingEntry>> = platforms.iter().map(|_| Vec::new()).collect();
    for (idx, entry) in routing {
        by_plat[idx].push(entry);
    }
    for ((plat, entries), links) in platforms.iter().zip(by_plat).zip(links) {
        let table = RoutingTable {
            platform: plat.name.clone(),
            // `BTreeMap` keeps the BV order deterministic (sorted by name).
            addresses: entries
                .into_iter()
                .map(|e| (e.bv_name, e.addresses))
                .collect(),
            links,
        };
        let dir = out.join("Routing").join(&plat.name);
        let io = |source| ExtractError::Io {
            path: dir.clone(),
            source,
        };
        fs::create_dir_all(&dir).map_err(io)?;
        fs::write(dir.join("routing.json"), serde_json::to_vec_pretty(&table)?).map_err(io)?;
    }
    Ok(())
}

/// The `index.json` manifest: platforms → base variants → variants → files.
/// `results` must be sorted by [`JobResult::sort_key`].
fn build_index(results: &[JobResult]) -> J {
    let platforms: Vec<J> = results
        .chunk_by(|a, b| a.plat_idx == b.plat_idx)
        .map(|plat_results| {
            let plat = &plat_results[0].plat;
            let base_variants: Vec<J> = plat_results
                .chunk_by(|a, b| a.bv_name == b.bv_name)
                .map(|bv_results| {
                    let variants: Vec<J> = bv_results.iter().map(variant_entry).collect();
                    json!({ "name": bv_results[0].bv_name, "variants": variants })
                })
                .collect();
            json!({
                "name": plat,
                "routing": format!("Routing/{plat}/routing.json"),
                "base_variants": base_variants,
            })
        })
        .collect();
    json!({
        "tool": format!("mcd-extract {}", env!("CARGO_PKG_VERSION")),
        "platforms": platforms,
    })
}

fn variant_entry(r: &JobResult) -> J {
    let mut sections = Map::new();
    for (dir, rel) in &r.files {
        sections
            .entry(dir.clone())
            .or_insert_with(|| J::Array(Vec::new()))
            .as_array_mut()
            .unwrap()
            .push(J::String(rel.clone()));
    }
    json!({
        "name": r.variant_name,
        "is_base": r.is_base,
        "files": sections,
    })
}

// ──────────────────────────────── path helpers ───────────────────────────────

/// A platform directory carries the `rt_index.xml` pool catalog.
fn is_platform_dir(dir: &Path) -> bool {
    dir.join("rt_index.xml").is_file()
}

/// Resolve the platforms to extract from `input`.
fn discover_platforms(input: &Path, filter: Option<&str>) -> Result<Vec<(String, PathBuf)>> {
    if !input.is_dir() {
        return Err(ExtractError::input(format!(
            "input is not a directory: {}",
            input.display()
        )));
    }
    if is_platform_dir(input) {
        let name = dir_name(input);
        if let Some(f) = filter.filter(|f| *f != name) {
            return Err(ExtractError::input(format!(
                "--platform {f} does not match the input platform {name}"
            )));
        }
        return Ok(vec![(name, input.to_path_buf())]);
    }

    let mut platforms: Vec<(String, PathBuf)> = fs::read_dir(input)
        .map_err(|e| ExtractError::input(format!("read input root {}: {e}", input.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && is_platform_dir(p))
        .map(|p| (dir_name(&p), p))
        .filter(|(name, _)| filter.is_none_or(|f| f == name))
        .collect();
    platforms.sort();
    if platforms.is_empty() {
        return Err(ExtractError::input(match filter {
            Some(f) => format!("no platform directory named {f} under {}", input.display()),
            None => format!(
                "no MCD platform directories found under {}",
                input.display()
            ),
        }));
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
