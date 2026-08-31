//! Ad-hoc diagnostic: hex-dump objects from one pool to understand the
//! decompressed layout. `cargo test -p mcd-pbl --test inspect -- --ignored --nocapture`

use std::path::{Path, PathBuf};

use mcd_pbl::Pool;

fn input_root() -> PathBuf {
    std::env::var("MCD_INPUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Input"))
}

fn dump(label: &str, bytes: &[u8]) {
    let tag = u16::from_le_bytes([bytes[0], bytes[1]]);
    eprintln!("--- {label}: len={} type_tag={tag:#06x} ---", bytes.len());
    for (i, chunk) in bytes.chunks(16).enumerate() {
        let hex: String = chunk.iter().map(|b| format!("{b:02x} ")).collect();
        let asc: String = chunk
            .iter()
            .map(|&b| {
                if (0x20..0x7f).contains(&b) {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        eprintln!("  {:04x}  {hex:<48} {asc}", i * 16);
    }
}

#[test]
#[ignore]
fn inspect_bl_bcm() {
    let dir = input_root().join("AU37X");
    let pool = Pool::open(&dir, "0.0.0@BL_BCM.sd").unwrap();
    eprintln!("pool has {} objects", pool.len());

    let mut with_sentinel = 0usize;
    let mut without = 0usize;
    let mut first_bad: Option<(u32, Vec<u8>)> = None;
    let mut first_good: Option<(u32, Vec<u8>)> = None;
    let mut bad_tags: std::collections::BTreeMap<u16, usize> = Default::default();

    for (hash, res) in pool.objects() {
        let bytes = res.unwrap();
        let tag = u16::from_le_bytes([bytes[0], bytes[1]]);
        if bytes.ends_with(&[0x23, 0x3E, 0x00]) {
            with_sentinel += 1;
            if first_good.is_none() {
                first_good = Some((hash, bytes));
            }
        } else {
            without += 1;
            *bad_tags.entry(tag).or_default() += 1;
            if first_bad.is_none() {
                first_bad = Some((hash, bytes));
            }
        }
    }
    eprintln!("with sentinel: {with_sentinel}, without: {without}");
    eprintln!("type tags among non-sentinel objects: {bad_tags:?}");
    if let Some((h, b)) = &first_good {
        dump(&format!("first WITH sentinel (hash {h:#010x})"), b);
    }
    if let Some((h, b)) = &first_bad {
        dump(&format!("first WITHOUT sentinel (hash {h:#010x})"), b);
    }
}
