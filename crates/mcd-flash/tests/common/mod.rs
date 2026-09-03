//! Shared scaffolding for the integration tests.
#![allow(dead_code)]

use std::path::Path;

use mcd_db::index::McdIndex;
use mcd_schema::ServicesFile;

/// 3-byte ALFID, no SDGs, separate `DRIVER` / `ERASE` / `DATA` blocks.
pub const LEGACY: &str = include_str!("../fixtures/legacy.odx");

/// 2-byte ALFID, spec-version SDGs, `FLASH_DATA` blocks with a logical block
/// index.
pub const MODERN: &str = include_str!("../fixtures/modern.odx");

/// The packed data set: `$MCD_ROOT`, else `dist/MCD_Data_Output[.zip]`.
/// `None` (after a `SKIPPED:` line) when neither exists.
pub fn open_index() -> Option<McdIndex> {
    let from_env = std::env::var("MCD_ROOT").ok();
    let candidates: Vec<&str> = match from_env.as_deref() {
        Some(path) => vec![path],
        None => vec![
            "../../dist/MCD_Data_Output.zip",
            "../../dist/MCD_Data_Output",
        ],
    };
    for candidate in candidates {
        let path = Path::new(candidate);
        if !path.exists() {
            continue;
        }
        // `scan` is directory-only; a ZIP opened as a directory indexes
        // nothing rather than failing.
        let opened = if path.is_dir() {
            McdIndex::scan(path)
        } else {
            McdIndex::open_zip(path)
        };
        return match opened {
            Ok(index) => Some(index),
            Err(e) => panic!("{candidate}: {e}"),
        };
    }
    println!("SKIPPED: no MCD_ROOT and no dist/MCD_Data_Output[.zip] — run `just package-data`");
    None
}

/// The service catalog `MCD_FLASH_SERVICES` points at, if set.
pub fn services() -> Option<ServicesFile> {
    let path = std::env::var_os("MCD_FLASH_SERVICES")?;
    let text = std::fs::read_to_string(&path).expect("read MCD_FLASH_SERVICES");
    Some(serde_json::from_str(&text).expect("parse services file"))
}

/// [`services`], or return from the test with a `SKIPPED:` line.
#[macro_export]
macro_rules! services_or_skip {
    () => {
        match $crate::common::services() {
            Some(s) => s,
            None => {
                println!("SKIPPED: set MCD_FLASH_SERVICES to a SVC_*.json catalog");
                return;
            }
        }
    };
}
