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

/// Top-level worker body: extract into a temp staging dir, then pack each
/// requested format. All progress goes through `tx`; the worker swallows
/// send errors (channel closed = GUI gone, just exit).
fn run_build(opts: BuildOptions, tx: UnboundedSender<JobMsg>) {
    macro_rules! send {
        ($msg:expr) => {{
            if tx.send($msg).is_err() {
                return;
            }
        }};
    }

    // ── Stage 1: extract into <out_dir>/mcd-data-staging
    let staging = opts.out_dir.join("mcd-data-staging");
    if staging.exists() {
        send!(JobMsg::Log(format!(
            "Wiping previous staging dir: {}",
            staging.display()
        )));
        if let Err(e) = std::fs::remove_dir_all(&staging) {
            send!(JobMsg::Done {
                ok: false,
                summary: format!("clear staging dir: {e}"),
            });
            return;
        }
    }
    if let Err(e) = std::fs::create_dir_all(&staging) {
        send!(JobMsg::Done {
            ok: false,
            summary: format!("create staging dir: {e}"),
        });
        return;
    }

    send!(JobMsg::Log(format!(
        "Extracting from {} to {} …",
        opts.input.display(),
        staging.display()
    )));
    let extract_opts = ExtractOptions {
        input: opts.input.clone(),
        out: staging.clone(),
        translations: opts.translations.clone(),
        platform: None,
        compact: false,
    };
    let tx_extract = tx.clone();
    let extract_cb = move |phase: ExtractPhase, done: u64, total: u64| {
        let label = match phase {
            ExtractPhase::DiscoveringPlatforms => "extract: discovering platforms",
            ExtractPhase::LoadingTranslations => "extract: loading translations",
            ExtractPhase::OpeningProjects => "extract: opening projects",
            ExtractPhase::PlanningJobs => "extract: planning jobs",
            ExtractPhase::Extracting => "extract: running",
            ExtractPhase::WritingIndex => "extract: writing index",
        };
        let _ = tx_extract.send(JobMsg::Progress {
            label: label.into(),
            done,
            total,
        });
    };
    let extract_result = run_extract(&extract_opts, Some(&extract_cb));
    let (stats, errors) = match extract_result {
        Ok((s, e)) => (s, e),
        Err(e) => {
            send!(JobMsg::Done {
                ok: false,
                summary: format!("extract failed: {e}"),
            });
            return;
        }
    };
    send!(JobMsg::Log(format!(
        "Extract: {} platforms, {} BVs, {} variant jobs, {} section files \
         + {} routing files in {:.1}s ({} errors)",
        stats.platforms,
        stats.base_variants,
        stats.variant_jobs,
        stats.section_files,
        stats.routing_files,
        stats.elapsed_secs,
        stats.error_count
    )));
    for err in errors.iter().take(20) {
        send!(JobMsg::Log(format!("  extract error: {err}")));
    }
    if errors.len() > 20 {
        send!(JobMsg::Log(format!(
            "  … and {} more extract errors",
            errors.len() - 20
        )));
    }

    // ── Stage 2: pack one ZIP per requested format.
    let _ = std::fs::create_dir_all(&opts.out_dir);
    let mut wrote: Vec<(PathBuf, PackStats)> = Vec::new();
    let formats: &[(Format, &str)] = match (opts.postcard, opts.json) {
        (true, true) => &[
            (Format::Postcard, "MCD_Data_Output.zip"),
            (Format::Json, "MCD_Data_Output_json.zip"),
        ],
        (true, false) => &[(Format::Postcard, "MCD_Data_Output.zip")],
        (false, true) => &[(Format::Json, "MCD_Data_Output_json.zip")],
        (false, false) => &[],
    };
    for (format, name) in formats {
        let out_zip = opts.out_dir.join(name);
        send!(JobMsg::Log(format!(
            "Packing {:?} ZIP -> {} …",
            format,
            out_zip.display()
        )));
        let tx_pack = tx.clone();
        let label: String = format!("pack ({:?}): {}", format, name);
        let pack_cb = move |done: u64, total: u64| {
            let _ = tx_pack.send(JobMsg::Progress {
                label: label.clone(),
                done,
                total,
            });
        };
        match pack_data(&staging, &out_zip, *format, Some(&pack_cb)) {
            Ok(stats) => {
                send!(JobMsg::Log(format!(
                    "  {} done: {} files, {} MiB ZIP, {:.1}s",
                    name,
                    stats.files,
                    stats.zip_bytes / (1024 * 1024),
                    stats.elapsed_secs
                )));
                wrote.push((out_zip, stats));
            }
            Err(e) => {
                send!(JobMsg::Done {
                    ok: false,
                    summary: format!("pack {} failed: {e}", name),
                });
                return;
            }
        }
    }

    // ── Stage 3: cleanup staging.
    if let Err(e) = std::fs::remove_dir_all(&staging) {
        send!(JobMsg::Log(format!(
            "note: could not remove staging dir {}: {e}",
            staging.display()
        )));
    }

    let summary = if wrote.is_empty() {
        "nothing to pack".to_string()
    } else {
        let parts: Vec<String> = wrote
            .iter()
            .map(|(p, s)| format!("{} ({} MiB)", p.display(), s.zip_bytes / (1024 * 1024)))
            .collect();
        format!("wrote {}", parts.join(", "))
    };
    let _ = tx.send(JobMsg::Done { ok: true, summary });
}
