//! Phase 1 validation — load each platform's string pools and sanity-check
//! the counts. `#[ignore]`d because it depends on the external `Input` tree:
//!
//! ```text
//! cargo test -p mcd-strings --test load -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};

use mcd_strings::StringStorage;

fn input_root() -> PathBuf {
    if let Ok(p) = std::env::var("MCD_INPUT") {
        return PathBuf::from(p);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Input")
}

#[test]
#[ignore = "depends on the external Input tree"]
fn load_all_platforms() {
    let root = input_root();
    assert!(root.is_dir(), "Input root not found: {}", root.display());

    let mut platforms = 0usize;
    for entry in std::fs::read_dir(&root).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.is_dir() {
            continue;
        }
        let storage =
            StringStorage::load(&dir).unwrap_or_else(|e| panic!("loading {}: {e}", dir.display()));
        eprintln!(
            "{}: {} ASCII strings, {} Unicode strings",
            dir.file_name().unwrap().to_string_lossy(),
            storage.ascii_len(),
            storage.unicode_len(),
        );
        assert!(
            storage.ascii_len() > 0,
            "{}: empty ASCII pool",
            dir.display()
        );
        assert!(
            storage.unicode_len() > 0,
            "{}: empty Unicode pool",
            dir.display()
        );
        platforms += 1;
    }
    assert_eq!(platforms, 4, "expected 4 platform directories");
}
