//! `mcd-extract` — command-line front-end for the MCD DB processor.
//!
//! The heavy orchestration (project loading, parallel section extraction,
//! manifest emission) lives in `mcd_extract::run_extract`; this binary is a
//! thin CLI around it so the packager GUI can call the same code in-process.
//!
//! See `mcd-extract/src/extract_all.rs` for the parallel architecture notes.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use indicatif::{ProgressBar, ProgressStyle};
use mimalloc::MiMalloc;
use rayon::prelude::*;

use mcd_extract::{ExtractOptions, ExtractPhase};
use mcd_objects::{load_object, print_value};

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

#[derive(Parser)]
#[command(
    name = "mcd-extract",
    version,
    about = "Extract MCD diagnostic JSON from raw MCD project pools"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Extract every diagnostic JSON section from an MCD project tree.
    Extract {
        /// MCD input: a single platform directory, or a root containing
        /// platform directories (`AU37X`, `VW38X`, …).
        input: PathBuf,
        /// Output directory for the generated JSON tree.
        #[arg(short, long)]
        out: PathBuf,
        /// `TRANSLATEDTEXT.csv` for DTC long-name translation. If omitted, DTC
        /// descriptions fall back to their raw text.
        #[arg(short, long)]
        translations: Option<PathBuf>,
        /// Restrict to one platform (by directory name) when `input` is a root.
        #[arg(short, long)]
        platform: Option<String>,
        /// Worker-thread count. Default: all P-cores, all but one E-core,
        /// no low-power E-cores.
        #[arg(short, long)]
        jobs: Option<usize>,
        /// Emit compact JSON instead of pretty-printed.
        #[arg(long)]
        compact: bool,
    },
    /// Debug: dump every object of one pool as indented text.
    DumpPool {
        /// Path to a pool `.db` file.
        pool: PathBuf,
        /// Write to this file instead of stdout.
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Debug: dump named objects of one pool as indented text.
    DumpObjects {
        /// Path to a pool `.db` file.
        pool: PathBuf,
        /// ObjectID names to dump.
        #[arg(required = true)]
        objects: Vec<String>,
        /// Write to this file instead of stdout.
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    init_tracing();
    match Cli::parse().command {
        Command::Extract {
            input,
            out,
            translations,
            platform,
            jobs,
            compact,
        } => {
            let errors = cmd_extract(
                ExtractOptions {
                    input,
                    out,
                    translations,
                    platform,
                    compact,
                },
                jobs,
            )?;
            if errors > 0 {
                std::process::exit(1);
            }
        }
        Command::DumpPool { pool, out } => cmd_dump_pool(&pool, out.as_deref())?,
        Command::DumpObjects { pool, objects, out } => {
            cmd_dump_objects(&pool, &objects, out.as_deref())?
        }
    }
    Ok(())
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

fn cmd_extract(opts: ExtractOptions, jobs: Option<usize>) -> Result<usize> {
    eprintln!(
        "worker pool: {}",
        mcd_db::topology::configure_global_pool(jobs)
    );
    if opts.translations.is_none() {
        eprintln!("note: no --translations given; DTC descriptions use raw text");
    }

    // Single progress bar — set its total when we enter the extract phase.
    let pb = ProgressBar::new(0);
    pb.set_style(
        ProgressStyle::with_template(
            "{spinner:.green} [{elapsed_precise}] [{wide_bar:.cyan/blue}] {pos}/{len} {msg}",
        )
        .unwrap()
        .progress_chars("##-"),
    );
    let pb_for_cb = pb.clone();
    let progress = move |phase: ExtractPhase, done: u64, total: u64| match phase {
        ExtractPhase::DiscoveringPlatforms => pb_for_cb.set_message("discovering platforms"),
        ExtractPhase::LoadingTranslations => pb_for_cb.set_message("loading translations"),
        ExtractPhase::OpeningProjects => pb_for_cb.set_message("opening projects"),
        ExtractPhase::PlanningJobs => pb_for_cb.set_message("planning jobs"),
        ExtractPhase::Extracting => {
            if pb_for_cb.length() != Some(total) {
                pb_for_cb.set_length(total);
            }
            pb_for_cb.set_position(done);
            pb_for_cb.set_message("extracting");
        }
        ExtractPhase::WritingIndex => pb_for_cb.set_message("writing index"),
    };

    let (stats, errors) =
        mcd_extract::run_extract(&opts, Some(&progress)).map_err(|e| anyhow::anyhow!("{e}"))?;
    pb.finish_and_clear();

    println!(
        "done in {:.1}s — {} platforms, {} BVs, {} variant jobs",
        stats.elapsed_secs, stats.platforms, stats.base_variants, stats.variant_jobs
    );
    println!(
        "wrote {} section files + {} routing files, {} error(s)",
        stats.section_files, stats.routing_files, stats.error_count
    );
    for e in errors.iter().take(30) {
        eprintln!("  ERROR {e}");
    }
    if errors.len() > 30 {
        eprintln!("  … and {} more", errors.len() - 30);
    }
    Ok(stats.error_count)
}

// ──────────────────────────────── debug dumps ────────────────────────────────

fn cmd_dump_pool(pool_path: &Path, out: Option<&Path>) -> Result<()> {
    let (dir, pool_id) = pool_dir_and_stem(pool_path)?;
    let strings = mcd_strings::StringStorage::load(&dir)
        .with_context(|| format!("load string pools from {}", dir.display()))?;
    let pool =
        mcd_pbl::Pool::open(&dir, &pool_id).with_context(|| format!("open pool {pool_id}"))?;

    let mut hashes: Vec<u32> = pool.hashes().collect();
    hashes.sort_unstable();
    eprintln!("dumping {} objects from {pool_id}", hashes.len());

    let chunks: Vec<String> = hashes
        .par_iter()
        .map(|&hash| render_object(&pool, &strings, hash))
        .collect();
    emit(&chunks.concat(), out)
}

fn cmd_dump_objects(pool_path: &Path, objects: &[String], out: Option<&Path>) -> Result<()> {
    let (dir, pool_id) = pool_dir_and_stem(pool_path)?;
    let strings = mcd_strings::StringStorage::load(&dir)
        .with_context(|| format!("load string pools from {}", dir.display()))?;
    let pool =
        mcd_pbl::Pool::open(&dir, &pool_id).with_context(|| format!("open pool {pool_id}"))?;

    let mut text = String::new();
    for object_id in objects {
        let hash = strings.ascii_hash(object_id);
        match pool.object(hash) {
            Some(Ok(bytes)) => match load_object(&bytes, &strings) {
                Ok(value) => text.push_str(&print_value(&value, object_id)),
                Err(e) => text.push_str(&format!("# {object_id}: PARSE ERROR: {e}\n")),
            },
            Some(Err(e)) => text.push_str(&format!("# {object_id}: DECOMPRESS ERROR: {e}\n")),
            None => text.push_str(&format!("# {object_id}: not found in {pool_id}\n")),
        }
    }
    emit(&text, out)
}

fn render_object(pool: &mcd_pbl::Pool, strings: &mcd_strings::StringStorage, hash: u32) -> String {
    let name = format!("object_{hash:08X}");
    match pool.object(hash) {
        Some(Ok(bytes)) => match load_object(&bytes, strings) {
            Ok(value) => print_value(&value, &name),
            Err(e) => format!("# {name}: PARSE ERROR: {e}\n"),
        },
        Some(Err(e)) => format!("# {name}: DECOMPRESS ERROR: {e}\n"),
        None => String::new(),
    }
}

fn emit(text: &str, out: Option<&Path>) -> Result<()> {
    match out {
        Some(path) => {
            std::fs::write(path, text).with_context(|| format!("write {}", path.display()))?;
            eprintln!("wrote {}", path.display());
        }
        None => print!("{text}"),
    }
    Ok(())
}

fn pool_dir_and_stem(pool_path: &Path) -> Result<(PathBuf, String)> {
    if pool_path.extension().and_then(|e| e.to_str()) != Some("db") {
        bail!("expected a pool .db file, got {}", pool_path.display());
    }
    let dir = pool_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let stem = pool_path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| anyhow::anyhow!("bad pool path: {}", pool_path.display()))?
        .to_string();
    Ok((dir, stem))
}
