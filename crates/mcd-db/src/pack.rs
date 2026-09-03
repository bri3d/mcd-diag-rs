//! Library function behind the `pack-data` binary.
//!
//! Builds an `MCD_Data_Output.zip` from a loose `MCD_Data_Output/` JSON tree,
//! transcoding each recognised section file to compact postcard on the way.
//! The `pack-data` CLI and the packager GUI both call `pack_data`.

use std::error::Error;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use rayon::prelude::*;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Sections copied into the ZIP — everything the GUI reads at runtime.
/// `Projects/`, `HSQLDB/` and `DTCs no trans/` are deliberately omitted.
pub const SECTIONS: &[&str] = &crate::index::SECTION_DIRS;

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
/// Returns the run summary. `progress` is called every `PROGRESS_STEP`
/// files appended. Callers should install `mimalloc` as the global allocator
/// (the binary and the packager GUI do).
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
    let stats = Mutex::new(PackStats {
        files: total,
        ..PackStats::default()
    });

    let started = Instant::now();
    jobs.par_iter().try_for_each(|job| -> Result<(), String> {
        let Some(packed) = pack_one(job, format)? else {
            return Ok(());
        };
        {
            let mut s = stats.lock().unwrap();
            s.input_bytes += packed.input_len as u64;
            s.output_bytes += packed.payload.len() as u64;
            if packed.transcoded {
                s.transcoded += 1;
            } else {
                s.copied += 1;
            }
        }
        writer
            .lock()
            .unwrap()
            .add(&packed.name, &packed.payload, opts)
            .map_err(|e| format!("ZIP append failed for {}: {e}", packed.name))
    })?;

    writer.into_inner().unwrap().zw.finish()?.into_inner()?;
    let mut stats = stats.into_inner().unwrap();
    stats.zip_bytes = fs::metadata(out)?.len();
    stats.elapsed_secs = started.elapsed().as_secs_f64();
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

/// A file ready to append: archive name, payload, and what happened to it.
struct Packed {
    name: String,
    payload: Vec<u8>,
    input_len: usize,
    transcoded: bool,
}

/// Read and (for `Postcard`) transcode one job. `Ok(None)` when the file
/// could not be read — logged and skipped.
fn pack_one(job: &FileJob, format: Format) -> Result<Option<Packed>, String> {
    let bytes = match fs::read(&job.abs) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("skipping {}: {e}", job.entry_rel);
            return Ok(None);
        }
    };
    let input_len = bytes.len();
    let packed = match format {
        Format::Postcard => transcode(job.section, &job.name, &bytes)
            .map_err(|e| format!("{}: {e}", job.entry_rel))?,
        Format::Json => None,
    };
    Ok(Some(match packed {
        Some(payload) => Packed {
            name: postcard_entry_name(&job.entry_rel),
            payload,
            input_len,
            transcoded: true,
        },
        None => Packed {
            name: job.entry_rel.clone(),
            payload: bytes,
            input_len,
            transcoded: false,
        },
    }))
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
    fn add(&mut self, name: &str, bytes: &[u8], opts: SimpleFileOptions) -> Result<(), ZipError> {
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
///
/// `Ok(None)`: not a section file, copy verbatim. A section file that will
/// not deserialise is a schema mismatch and fails the pack — shipping it as
/// JSON would still produce a ZIP that loads.
fn transcode(section: &str, name: &str, bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let Some(stem) = name.strip_suffix(".json") else {
        return Ok(None);
    };

    macro_rules! pc {
        ($t:ty) => {{
            let value = crate::decode::decode::<$t>(bytes, name)
                .map_err(|e| format!("does not match its {} schema: {e}", stringify!($t)))?;
            Ok(Some(
                postcard::to_stdvec(&value).map_err(|e| format!("postcard encode failed: {e}"))?,
            ))
        }};
    }

    mcd_schema::dispatch_section!(section, stem, pc, Ok(None))
}
