//! `pack-data` — bundle the runtime MCD data set into a single ZIP.
//!
//! Thin CLI wrapper around [`mcd_db::pack::pack_data`]; see that module
//! for the design rationale (parallel layout, postcard transcoding, etc.).
//!
//! Run via:
//!
//! ```bash
//! cargo run --release -p mcd-db --features tools --bin pack-data -- \
//!   --mcd-root ../MCD_Data_Output --out dist/MCD_Data_Output.zip
//! ```

use std::error::Error;
use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use mcd_db::pack::{pack_data, Format};
use mcd_db::topology;
use mimalloc::MiMalloc;

/// The Windows system allocator serialises threads doing intensive
/// small-object allocation; `parse` + `to_stdvec` both do.  Per-thread heaps
/// remove the contention — the same reason the `mcd-extract` CLI uses it.
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

#[derive(Debug, Parser)]
#[command(version, about = "Pack the runtime MCD data set into a single ZIP")]
struct Args {
    /// Path to the loose MCD_Data_Output directory.
    #[arg(long)]
    mcd_root: PathBuf,
    /// Output ZIP path.
    #[arg(long, default_value = "MCD_Data_Output.zip")]
    out: PathBuf,
    /// Section-file encoding in the output ZIP.
    #[arg(long, value_enum, default_value_t = FormatArg::Postcard)]
    format: FormatArg,
    /// Worker-thread count. Default: all P-cores, all but one E-core, no
    /// low-power E-cores.
    #[arg(short, long)]
    jobs: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum FormatArg {
    Postcard,
    Json,
}

impl From<FormatArg> for Format {
    fn from(f: FormatArg) -> Self {
        match f {
            FormatArg::Postcard => Format::Postcard,
            FormatArg::Json => Format::Json,
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::builder()
                .with_default_directive("info".parse().unwrap())
                .from_env_lossy(),
        )
        .init();

    let args = Args::parse();
    tracing::info!(
        "worker pool: {}",
        topology::configure_global_pool(args.jobs)
    );

    pack_data(&args.mcd_root, &args.out, args.format.into(), None)
        .map_err(|e| -> Box<dyn Error> { e.to_string().into() })?;
    Ok(())
}
