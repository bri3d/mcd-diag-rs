//! Phase 1 validation — open every pool in every platform of the `Input` tree
//! and decompress every object. Heavy (~900 MB of input), so `#[ignore]`d:
//!
//! ```text
//! cargo test -p mcd-pbl --release --test scan -- --ignored --nocapture
//! ```
//!
//! The real container-layer invariant is that every object decompresses to
//! exactly its locator's `decompressed_size` (enforced inside `Pool::object_at`,
//! so any `Err` here is a failure). As a structural sanity check we also
//! confirm the *only* objects that do not end with the `#>\0` object sentinel
//! are `MCD_DB_TABLE_PARAMETER` (type `0x00AC`), which carries a trailing
//! "named stream" framing ending in `#<\0` instead.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mcd_pbl::Pool;

const END_OBJECT: [u8; 3] = [0x23, 0x3E, 0x00]; // "#>\0"
const END_NAMED_STREAM: [u8; 3] = [0x23, 0x3C, 0x00]; // "#<\0"
const MCD_DB_TABLE_PARAMETER: u16 = 0x00AC;

fn input_root() -> PathBuf {
    std::env::var("MCD_INPUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Input"))
}

#[test]
#[ignore = "heavy: scans the full multi-hundred-MB Input tree"]
fn scan_all_pools() {
    let root = input_root();
    assert!(root.is_dir(), "Input root not found: {}", root.display());

    let mut platforms = 0usize;
    let mut pools = 0usize;
    let mut objects = 0usize;
    let mut failures: Vec<String> = Vec::new();
    // Type tags of objects that do not end with the `#>\0` sentinel.
    let mut non_sentinel: BTreeMap<u16, usize> = BTreeMap::new();

    for platform in read_dirs(&root) {
        platforms += 1;
        for db in db_files(&platform) {
            let pool_id = db.file_stem().unwrap().to_string_lossy().into_owned();
            let pool = match Pool::open(&platform, &pool_id) {
                Ok(p) => p,
                Err(e) => {
                    failures.push(format!("{pool_id}: open failed: {e}"));
                    continue;
                }
            };
            pools += 1;
            for (hash, result) in pool.objects() {
                objects += 1;
                match result {
                    Ok(bytes) if bytes.len() < 5 => failures.push(format!(
                        "{pool_id}: object {hash:#010x} too short ({})",
                        bytes.len()
                    )),
                    Ok(bytes) => {
                        if !bytes.ends_with(&END_OBJECT) {
                            let tag = u16::from_le_bytes([bytes[0], bytes[1]]);
                            *non_sentinel.entry(tag).or_default() += 1;
                            if tag == MCD_DB_TABLE_PARAMETER && !bytes.ends_with(&END_NAMED_STREAM)
                            {
                                failures.push(format!(
                                    "{pool_id}: object {hash:#010x} (0x00AC) ends with neither sentinel"
                                ));
                            }
                        }
                    }
                    Err(e) => failures.push(format!("{pool_id}: object {hash:#010x}: {e}")),
                }
            }
        }
    }

    eprintln!("scanned {platforms} platforms, {pools} pools, {objects} objects");
    eprintln!("non-`#>\\0` object type tags: {non_sentinel:?}");
    for f in failures.iter().take(40) {
        eprintln!("  FAIL {f}");
    }

    assert!(
        failures.is_empty(),
        "{} object(s) failed validation",
        failures.len()
    );
    assert!(objects > 0, "scanned zero objects — wrong Input path?");

    // Every non-sentinel object must be the known named-stream exception.
    let unexpected: Vec<u16> = non_sentinel
        .keys()
        .copied()
        .filter(|&t| t != MCD_DB_TABLE_PARAMETER)
        .collect();
    assert!(
        unexpected.is_empty(),
        "unexpected non-sentinel object types: {unexpected:04x?}"
    );
}

fn read_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    v.sort();
    v
}

fn db_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "db"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}
