//! Container parsing against synthetic documents of both generations, plus an
//! optional sweep over real containers.
//!
//! The synthetic documents mirror the structures real containers use; no
//! proprietary data is committed. Point `MCD_FLASH_ODX` at a directory of
//! `.odx` files to also exercise the real ones.

use mcd_flash::{BlockType, FlashContainer, SpecVersion};

/// Legacy layout: 3-byte ALFID, no SDGs, separate DRIVER / ERASE / DATA blocks.
const LEGACY: &str = include_str!("fixtures/legacy.odx");

/// Modern layout: 2-byte ALFID, spec-version SDGs, FLASH_DATA blocks carrying
/// a logical block index.
const MODERN: &str = include_str!("fixtures/modern.odx");

#[test]
fn legacy_container() {
    let c = FlashContainer::parse(LEGACY).unwrap();
    let (mem, session) = c.sole_session().expect("one ECU-MEM, one session");

    assert_eq!(c.short_name, "FL_TEST0001");
    assert_eq!(
        session.sa2.as_deref(),
        Some(&[0x68, 0x03, 0x81, 0x4A, 0x10][..])
    );

    // No SDGs, so both versions fall to their defaults, which select the
    // 3-byte ALFID array and the addressed checkMemory request.
    assert_eq!(session.ecu_mem_spec_version, SpecVersion::V2_0_0);
    assert_eq!(session.vw80126_version, SpecVersion::V1_2_0);

    let alfids = session.alfids().unwrap().unwrap();
    assert_eq!(alfids.erase.address_bytes, 1);
    assert_eq!(alfids.erase.length_bytes, 0);
    assert_eq!(alfids.download.address_bytes, 1);
    assert_eq!(alfids.download.length_bytes, 4);
    assert_eq!(alfids.check.address_bytes, 1);
    assert!(!alfids.check_memory_is_v20());

    // Trailing spaces are trimmed so idents compare against a live read.
    assert_eq!(
        session.expected_idents[0].values,
        vec!["1K0906259Q", "06K907425J"]
    );

    let blocks = mem.blocks_of(session).unwrap();
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0].block_type, BlockType::Driver);
    assert_eq!(blocks[1].block_type, BlockType::Erase);
    assert_eq!(blocks[2].block_type, BlockType::Data);
    assert!(blocks[0].block_type.carries_payload());
    assert!(blocks[1].block_type.needs_erase());
    assert!(!blocks[1].block_type.carries_payload());

    // Address text width is formatting: "0001" and "01" both mean 1.
    assert_eq!(blocks[1].segments[0].source_start_address, 1);
    assert_eq!(blocks[2].segments[0].source_start_address, 1);
    assert_eq!(blocks[0].segments[0].source_start_address, 0x30);
    assert_eq!(blocks[2].segments[0].uncompressed_size, Some(130_560));

    let data = mem.payload_of(blocks[2]).unwrap();
    assert_eq!(data.data_format_identifier(), 0xAA);
    assert_eq!(data.compression_type(), 0x0A);
    assert_eq!(data.encryption_type(), 0x0A);
    assert_eq!(data.data.len(), 8);
    assert_eq!(
        mem.payload_of(blocks[0]).unwrap().data_format_identifier(),
        0
    );

    // Signature precedes checksum in the checkMemory record.
    assert_eq!(
        session.check_memory_record("DB_01DATA"),
        vec![0xAA, 0xBB, 0xCC, 0xDD, 0xE3, 0xB4, 0xA4, 0x8C]
    );
    assert!(session.check_memory_record("DB_0DRIVE").is_empty());

    assert_eq!(c.layer_refs_for(mem), ["EV_TEST_001", "BV_TestUDS"]);
    let sd = &c.connectors[0].session_descs[0];
    assert_eq!(sd.direction.as_deref(), Some("DOWNLOAD"));
    assert_eq!(sd.diag_comm_snref.as_deref(), Some("SinglJob_FlashJobUDS"));
    assert_eq!(
        c.connectors[0].ident_descs[0].ident_if_snref.as_deref(),
        Some("EI_VWSparePartNumbe")
    );
}

#[test]
fn modern_container() {
    let c = FlashContainer::parse(MODERN).unwrap();
    let (mem, session) = c.sole_session().unwrap();

    assert_eq!(session.ecu_mem_spec_version, SpecVersion::V3_0_0);
    assert_eq!(session.vw80126_version, SpecVersion::V2_0_0);

    let alfids = session.alfids().unwrap().unwrap();
    assert_eq!(alfids.download.address_bytes, 1);
    assert_eq!(alfids.download.length_bytes, 4);
    assert_eq!(alfids.check, mcd_flash::FormatId::default());
    assert!(alfids.check_memory_is_v20());

    let blocks = mem.blocks_of(session).unwrap();
    assert_eq!(blocks[0].block_type, BlockType::FlashData);
    assert!(blocks[0].block_type.needs_erase());
    assert!(blocks[0].block_type.carries_payload());
    assert_eq!(blocks[0].logical_block_index, Some(1));
    assert_eq!(blocks[0].segments[0].uncompressed_size, Some(1_048_320));

    // An all-zero checksum still yields a record; the ECU is told zero.
    assert_eq!(session.check_memory_record("DB_01FLASHDATA"), vec![0; 4]);
}

#[test]
fn missing_alfid_is_fatal_only_above_ecu_mem_3_0_0() {
    let without = MODERN.replace(
        r#"<SECURITY-METHOD TYPE="A_ASCIISTRING">ALFID</SECURITY-METHOD>"#,
        r#"<SECURITY-METHOD TYPE="A_ASCIISTRING">UNKNOWN</SECURITY-METHOD>"#,
    );
    let c = FlashContainer::parse(&without).unwrap();
    let (_, session) = c.sole_session().unwrap();
    assert!(session.alfids().is_err());

    let legacy_spec = without.replace("3.0.0", "2.0.0");
    let c = FlashContainer::parse(&legacy_spec).unwrap();
    let (_, session) = c.sole_session().unwrap();
    assert!(session.alfids().unwrap().is_none());
}

#[test]
fn rejects_non_flash_documents() {
    assert!(FlashContainer::parse("<ODX><DIAG-LAYER-CONTAINER/></ODX>").is_err());
    assert!(FlashContainer::parse("<NOTODX/>").is_err());
}

/// Sweeps real containers when `MCD_FLASH_ODX` names a directory of `.odx`
/// files. Skips when unset or empty, so a clean checkout still passes.
#[test]
fn real_containers() {
    let Some(dir) = std::env::var_os("MCD_FLASH_ODX") else {
        println!("SKIPPED: set MCD_FLASH_ODX to a directory of .odx containers");
        return;
    };
    let mut files: Vec<_> = walk(std::path::Path::new(&dir));
    files.sort();
    if files.is_empty() {
        println!("SKIPPED: no .odx files under {}", dir.to_string_lossy());
        return;
    }

    for path in files {
        let xml = std::fs::read_to_string(&path).unwrap();
        let c = FlashContainer::parse(&xml).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let (mem, session) = c
            .sole_session()
            .unwrap_or_else(|| panic!("{}: not a single-session container", path.display()));

        let alfids = session
            .alfids()
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));

        // Every block resolves, and every payload-carrying block announces a
        // length for RequestDownload.
        let blocks = mem
            .blocks_of(session)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(!blocks.is_empty(), "{}: no blocks", path.display());
        for block in &blocks {
            let payload = mem
                .payload_of(block)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(
                !block.segments.is_empty(),
                "{}: {} has no segments",
                path.display(),
                block.short_name
            );
            if block.block_type.carries_payload() {
                assert!(
                    block.segments[0].uncompressed_size.is_some(),
                    "{}: {} announces no length",
                    path.display(),
                    block.short_name
                );
                assert!(
                    !payload.data.is_empty(),
                    "{}: {} has no payload",
                    path.display(),
                    block.short_name
                );
            }
        }

        println!(
            "{}: {} blocks, alfid={:?}, ecu-mem {} / vw80126 {}",
            path.file_name().unwrap().to_string_lossy(),
            blocks.len(),
            alfids.map(|a| (a.erase.to_byte(), a.download.to_byte(), a.check.to_byte())),
            session.ecu_mem_spec_version,
            session.vw80126_version,
        );
    }
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("odx"))
        {
            out.push(path);
        }
    }
    out
}
