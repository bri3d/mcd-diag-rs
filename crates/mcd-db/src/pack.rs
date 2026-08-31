//! Library function behind the `pack-data` binary.
//!
//! Builds an `MCD_Data_Output.zip` from a loose `MCD_Data_Output/` JSON tree,
//! transcoding each recognised section file to compact postcard on the way.
//! The `pack-data` CLI is a thin wrapper around [`pack_data`]; the iced
//! packager GUI calls the same function so the two share one code path.
//!
//! See `src/bin/pack_data.rs` for the full design rationale (parallel layout,
//! `mimalloc` rationale, transcoding rules).

use std::error::Error;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use rayon::prelude::*;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::model::{
    BasicSettingsFile, DidDef, Dtc, EcuVariantPattern, FreezeFrameRecord, OutputTestsFile,
    RoutingTable, ServicesFile,
};

/// Sections copied into the ZIP — everything the GUI reads at runtime.
/// `Projects/`, `HSQLDB/` and `DTCs no trans/` are deliberately omitted.
pub const SECTIONS: &[&str] = &[
    "PIDs",
    "Adapts",
    "Coding",
    "DTCs",
    "FreezeFrame",
    "BasicSettings",
    "OutputTests",
    "Patterns",
    "Routing",
    "Services",
];

/// Encoding of the recognised section files in the output ZIP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Transcode each recognised section file to compact binary postcard.
    Postcard,
    /// Copy every section file verbatim as readable JSON.
    Json,
}

/// Summary of a completed pack run.
#[derive(Debug, Default, Clone)]
pub struct PackStats {
    pub files: u64,
    pub transcoded: u64,
    pub copied: u64,
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub zip_bytes: u64,
    pub elapsed_secs: f64,
}

/// Progress callback — invoked with `(written_so_far, total_files)` every
/// `PROGRESS_STEP` files. Implementors should be cheap and non-blocking.
pub type ProgressFn<'a> = &'a (dyn Fn(u64, u64) + Send + Sync);

/// Pack the loose `mcd_root` JSON tree into `out` as one ZIP.
///
/// Returns the run summary. `progress` is called every 1000 files appended.
///
/// The Windows system allocator serialises threads doing intensive
/// small-object allocation (`parse` + `to_stdvec` both do).  Callers that
/// hammer this function in a hot loop should set [`mimalloc`] as the global
/// allocator — the `pack-data` binary does so; the packager GUI does too.
pub fn pack_data(
    mcd_root: &Path,
    out: &Path,
    format: Format,
    progress: Option<ProgressFn<'_>>,
) -> Result<PackStats, Box<dyn Error + Send + Sync>> {
    if !mcd_root.is_dir() {
        return Err(format!("{} is not a directory", mcd_root.display()).into());
    }
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    // No-op if the host already configured rayon (CLI `--jobs`, packager GUI).
    let pool = crate::topology::configure_global_pool(None);

    let mut jobs: Vec<FileJob> = Vec::new();
    for &section in SECTIONS {
        let dir = mcd_root.join(section);
        if !dir.is_dir() {
            tracing::warn!("skipping absent section: {section}");
            continue;
        }
        collect_files(&dir, section, section, &mut jobs)?;
    }
    let total = jobs.len() as u64;
    tracing::info!(
        files = jobs.len(),
        threads = rayon::current_num_threads(),
        pool = %pool,
        format = ?format,
        "packing"
    );

    let file = File::create(out)?;
    let opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let writer = Mutex::new(Writer {
        zw: ZipWriter::new(BufWriter::new(file)),
        written: 0,
        total,
        progress,
    });

    let transcoded = AtomicU64::new(0);
    let copied = AtomicU64::new(0);
    let input_bytes = AtomicU64::new(0);
    let output_bytes = AtomicU64::new(0);

    let started = Instant::now();
    jobs.par_iter().try_for_each(|job| -> Result<(), String> {
        let bytes = match fs::read(&job.abs) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("skipping {}: {e}", job.entry_rel);
                return Ok(());
            }
        };
        input_bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);

        let packed = match format {
            Format::Postcard => transcode(job.section, &job.name, &bytes),
            Format::Json => None,
        };
        let (name, payload) = match packed {
            Some(packed) => {
                transcoded.fetch_add(1, Ordering::Relaxed);
                (postcard_entry_name(&job.entry_rel), packed)
            }
            None => {
                copied.fetch_add(1, Ordering::Relaxed);
                (job.entry_rel.clone(), bytes)
            }
        };
        output_bytes.fetch_add(payload.len() as u64, Ordering::Relaxed);

        writer
            .lock()
            .unwrap()
            .add(&name, &payload, opts)
            .map_err(|e| format!("ZIP append failed for {name}: {e}"))
    })?;

    writer.into_inner().unwrap().zw.finish()?.into_inner()?;
    let zip_bytes = fs::metadata(out)?.len();
    let elapsed_secs = started.elapsed().as_secs_f64();
    let stats = PackStats {
        files: total,
        transcoded: transcoded.load(Ordering::Relaxed),
        copied: copied.load(Ordering::Relaxed),
        input_bytes: input_bytes.load(Ordering::Relaxed),
        output_bytes: output_bytes.load(Ordering::Relaxed),
        zip_bytes,
        elapsed_secs,
    };
    tracing::info!(
        out = %out.display(),
        transcoded = stats.transcoded,
        copied = stats.copied,
        input_mib = stats.input_bytes / (1024 * 1024),
        packed_mib = stats.output_bytes / (1024 * 1024),
        zip_mib = stats.zip_bytes / (1024 * 1024),
        elapsed_s = stats.elapsed_secs as u64,
        "ZIP written"
    );
    Ok(stats)
}

/// One file to pack: its absolute path, the forward-slash archive path, the
/// bare file name, and the top-level section (which picks a transcode type).
struct FileJob {
    abs: PathBuf,
    entry_rel: String,
    name: String,
    section: &'static str,
}

/// The ZIP being written, behind a `Mutex` — the one serialised resource.
struct Writer<'a> {
    zw: ZipWriter<BufWriter<File>>,
    written: u64,
    total: u64,
    progress: Option<ProgressFn<'a>>,
}

const PROGRESS_STEP: u64 = 1000;

impl<'a> Writer<'a> {
    fn add(
        &mut self,
        name: &str,
        bytes: &[u8],
        opts: SimpleFileOptions,
    ) -> Result<(), Box<dyn Error>> {
        self.zw.start_file(name, opts)?;
        self.zw.write_all(bytes)?;
        self.written += 1;
        if self.written.is_multiple_of(PROGRESS_STEP) || self.written == self.total {
            if let Some(cb) = self.progress {
                cb(self.written, self.total);
            }
            if self.written.is_multiple_of(25_000) {
                tracing::info!("packed {} / {} files", self.written, self.total);
            }
        }
        Ok(())
    }
}

/// Recursively gather every file under `abs` into `jobs`.
fn collect_files(
    abs: &Path,
    rel: &str,
    section: &'static str,
    jobs: &mut Vec<FileJob>,
) -> std::io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(abs)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_rel = format!("{rel}/{name}");
        let ft = entry.file_type()?;
        if ft.is_dir() {
            collect_files(&entry.path(), &child_rel, section, jobs)?;
        } else if ft.is_file() {
            jobs.push(FileJob {
                abs: entry.path(),
                entry_rel: child_rel,
                name,
                section,
            });
        }
    }
    Ok(())
}

/// `<stem>.json` → `<stem>.postcard`.
fn postcard_entry_name(json_rel: &str) -> String {
    format!("{}postcard", &json_rel[..json_rel.len() - "json".len()])
}

/// Transcode a recognised JSON section file to postcard bytes.
fn transcode(section: &str, name: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    let stem = name.strip_suffix(".json")?;

    macro_rules! pc {
        ($t:ty) => {{
            match crate::decode::decode::<$t>(bytes, name) {
                Ok(value) => match postcard::to_stdvec(&value) {
                    Ok(packed) => Some(packed),
                    Err(e) => {
                        tracing::warn!(
                            "{section}/{name}: postcard encode failed ({e}); copying as JSON"
                        );
                        None
                    }
                },
                Err(e) => {
                    tracing::warn!("{section}/{name}: JSON parse failed ({e}); copying as JSON");
                    None
                }
            }
        }};
    }

    match section {
        "PIDs" if stem.starts_with("MWB_") => pc!(Vec<DidDef>),
        "Adapts" if stem.starts_with("ADP_") => pc!(Vec<DidDef>),
        "Coding" if stem.starts_with("VRC_") => pc!(Vec<DidDef>),
        "DTCs" if stem.starts_with("DTCDOP_") => pc!(Vec<Dtc>),
        "FreezeFrame" if stem.starts_with("FF_") => pc!(Vec<FreezeFrameRecord>),
        "Patterns" if stem.starts_with("PAT_") => pc!(EcuVariantPattern),
        "BasicSettings" if stem.starts_with("BS_") => pc!(BasicSettingsFile),
        "OutputTests" if stem.starts_with("OT_") => pc!(OutputTestsFile),
        "Services" if stem.starts_with("SVC_") => pc!(ServicesFile),
        "Routing" if stem == "routing" => pc!(RoutingTable),
        _ => None,
    }
}
