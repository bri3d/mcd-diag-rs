//! Phase 2 validation — parse every object in every pool of every platform
//! and confirm each one parses without error and consumes its whole stream
//! (leaving exactly the 3-byte trailer). Heavy, so `#[ignore]`d:
//!
//! ```text
//! cargo test -p mcd-objects --release --test parse -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mcd_objects::load_object;
use mcd_pbl::Pool;
use mcd_strings::StringStorage;

fn input_root() -> PathBuf {
    std::env::var("MCD_INPUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Input"))
}

#[test]
#[ignore = "heavy: parses every object in the full Input tree"]
fn parse_all_objects() {
    let root = input_root();
    assert!(root.is_dir(), "Input root not found: {}", root.display());

    let mut platforms = 0usize;
    let mut pools = 0usize;
    let mut objects = 0usize;
    let mut errors = 0usize;
    // First error message seen per pool, capped, for triage.
    let mut samples: Vec<String> = Vec::new();
    // Count of parsed objects by `#OBJECT_TYPE` (sanity: coverage breadth).
    let mut type_counts: BTreeMap<String, usize> = BTreeMap::new();

    for platform in sorted_dirs(&root) {
        platforms += 1;
        let strings = StringStorage::load(&platform)
            .unwrap_or_else(|e| panic!("strings for {}: {e}", platform.display()));

        for db in db_files(&platform) {
            let pool_id = db.file_stem().unwrap().to_string_lossy().into_owned();
            let pool = match Pool::open(&platform, &pool_id) {
                Ok(p) => p,
                Err(e) => {
                    errors += 1;
                    samples.push(format!("{pool_id}: open: {e}"));
                    continue;
                }
            };
            pools += 1;
            for (hash, decompressed) in pool.objects() {
                objects += 1;
                let bytes = match decompressed {
                    Ok(b) => b,
                    Err(e) => {
                        errors += 1;
                        if samples.len() < 60 {
                            samples.push(format!("{pool_id} {hash:#010x}: decompress: {e}"));
                        }
                        continue;
                    }
                };
                match load_object(&bytes, &strings) {
                    Ok(value) => {
                        let ty = value.object_type().unwrap_or("<collection>").to_string();
                        *type_counts.entry(ty).or_default() += 1;
                    }
                    Err(e) => {
                        errors += 1;
                        if samples.len() < 60 {
                            samples.push(format!("{pool_id} {hash:#010x}: {e}"));
                        }
                    }
                }
            }
        }
    }

    eprintln!("parsed {objects} objects in {pools} pools across {platforms} platforms");
    eprintln!("distinct top-level object types: {}", type_counts.len());
    eprintln!("errors: {errors}");
    for s in samples.iter().take(60) {
        eprintln!("  ERR {s}");
    }

    assert_eq!(platforms, 4, "expected 4 platform directories");
    assert!(objects > 3_000_000, "expected >3M objects, got {objects}");
    assert_eq!(errors, 0, "{errors} object(s) failed to parse");
}

fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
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
