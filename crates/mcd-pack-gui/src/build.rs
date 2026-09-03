//! Background worker — runs the extract + pack pipeline on a dedicated thread
//! and streams progress back to the GUI as [`JobMsg`]s.
//!
//! Returned as a `futures::Stream<Item = JobMsg>` so the GUI can plug it
//! straight into `iced::Task::stream(...)`.

use std::path::PathBuf;

use tokio::sync::mpsc::{self, UnboundedSender};
use tokio_stream::wrappers::UnboundedReceiverStream;

use mcd_db::pack::{pack_data, Format, PackStats};
use mcd_extract::{run_extract, ExtractOptions, ExtractPhase};

#[derive(Debug, Clone)]
pub struct BuildOptions {
    pub input: PathBuf,
    pub translations: Option<PathBuf>,
    pub out_dir: PathBuf,
    pub postcard: bool,
    pub json: bool,
}

#[derive(Debug, Clone)]
pub enum JobMsg {
    Log(String),
    Progress {
        label: String,
        done: u64,
        total: u64,
    },
    Done {
        ok: bool,
        summary: String,
    },
}

/// Spawn the worker thread and return a stream that yields its [`JobMsg`]s.
pub fn spawn(opts: BuildOptions) -> UnboundedReceiverStream<JobMsg> {
    let (tx, rx) = mpsc::unbounded_channel::<JobMsg>();
    std::thread::Builder::new()
        .name("mcd-pack-gui-worker".into())
        .spawn(move || run_build(opts, tx))
        .expect("spawn worker thread");
    UnboundedReceiverStream::new(rx)
}

/// Worker body: the pipeline's outcome becomes the one `Done` message. Send
/// errors are ignored — a closed channel means the GUI is gone.
fn run_build(opts: BuildOptions, tx: UnboundedSender<JobMsg>) {
    let (ok, summary) = match pipeline(&opts, &tx) {
        Ok(summary) => (true, summary),
        Err(summary) => (false, summary),
    };
    let _ = tx.send(JobMsg::Done { ok, summary });
}

/// Extract into `<out_dir>/mcd-data-staging`, pack each requested format,
/// remove the staging dir. Returns the summary line.
fn pipeline(opts: &BuildOptions, tx: &UnboundedSender<JobMsg>) -> Result<String, String> {
    let log = |line: String| {
        let _ = tx.send(JobMsg::Log(line));
    };
    let progress = |label: String, done: u64, total: u64| {
        let _ = tx.send(JobMsg::Progress { label, done, total });
    };

    let staging = opts.out_dir.join("mcd-data-staging");
    if staging.exists() {
        log(format!(
            "Wiping previous staging dir: {}",
            staging.display()
        ));
        std::fs::remove_dir_all(&staging).map_err(|e| format!("clear staging dir: {e}"))?;
    }
    std::fs::create_dir_all(&staging).map_err(|e| format!("create staging dir: {e}"))?;

    log(format!(
        "Extracting from {} to {} …",
        opts.input.display(),
        staging.display()
    ));
    let extract_opts = ExtractOptions {
        input: opts.input.clone(),
        out: staging.clone(),
        translations: opts.translations.clone(),
        platform: None,
        compact: false,
    };
    let extract_cb = |phase: ExtractPhase, done: u64, total: u64| {
        let label = match phase {
            ExtractPhase::DiscoveringPlatforms => "extract: discovering platforms",
            ExtractPhase::LoadingTranslations => "extract: loading translations",
            ExtractPhase::OpeningProjects => "extract: opening projects",
            ExtractPhase::PlanningJobs => "extract: planning jobs",
            ExtractPhase::Extracting => "extract: running",
            ExtractPhase::WritingIndex => "extract: writing index",
        };
        progress(label.into(), done, total);
    };
    let (stats, errors) = run_extract(&extract_opts, Some(&extract_cb))
        .map_err(|e| format!("extract failed: {e}"))?;
    log(format!(
        "Extract: {} platforms, {} BVs, {} variant jobs, {} section files \
         + {} routing files in {:.1}s ({} errors)",
        stats.platforms,
        stats.base_variants,
        stats.variant_jobs,
        stats.section_files,
        stats.routing_files,
        stats.elapsed_secs,
        stats.error_count
    ));
    for err in errors.iter().take(20) {
        log(format!("  extract error: {err}"));
    }
    if errors.len() > 20 {
        log(format!("  … and {} more extract errors", errors.len() - 20));
    }

    let _ = std::fs::create_dir_all(&opts.out_dir);
    let formats = [
        (opts.postcard, Format::Postcard, "MCD_Data_Output.zip"),
        (opts.json, Format::Json, "MCD_Data_Output_json.zip"),
    ];
    let mut wrote: Vec<(PathBuf, PackStats)> = Vec::new();
    for (format, name) in formats
        .iter()
        .filter(|(on, ..)| *on)
        .map(|(_, f, n)| (*f, *n))
    {
        let out_zip = opts.out_dir.join(name);
        log(format!("Packing {format:?} ZIP -> {} …", out_zip.display()));
        let label = format!("pack ({format:?}): {name}");
        let pack_cb = |done: u64, total: u64| progress(label.clone(), done, total);
        let stats = pack_data(&staging, &out_zip, format, Some(&pack_cb))
            .map_err(|e| format!("pack {name} failed: {e}"))?;
        log(format!(
            "  {name} done: {} files, {} MiB ZIP, {:.1}s",
            stats.files,
            stats.zip_bytes / (1024 * 1024),
            stats.elapsed_secs
        ));
        wrote.push((out_zip, stats));
    }

    if let Err(e) = std::fs::remove_dir_all(&staging) {
        log(format!(
            "note: could not remove staging dir {}: {e}",
            staging.display()
        ));
    }

    if wrote.is_empty() {
        return Ok("nothing to pack".to_string());
    }
    let parts: Vec<String> = wrote
        .iter()
        .map(|(p, s)| format!("{} ({} MiB)", p.display(), s.zip_bytes / (1024 * 1024)))
        .collect();
    Ok(format!("wrote {}", parts.join(", ")))
}
