//! `gen-fixture` — build an **interactive** `FakeCanAdapter` `.can` fixture
//! from the MCD diagnostic database so the diagnostics GUI can be clicked
//! through offline, with no J2534 / Panda hardware attached.
//!
//! Run via:
//!
//! ```bash
//! cargo run --release -p mcd-db --features tools \
//!   --bin gen-fixture -- \
//!   --mcd-root ../MCD_Data_Output \
//!   --platform VW37X --bv BV_EnginContrModul1UDS \
//!   [--ev EV_ECM...] [--out ecm.can] [--dtc-count 6]
//! ```
//!
//! The fixture is `# mode: interactive` (request-keyed table lookup). It
//! carries `0xF19E`/`0xF1A2` for the chosen variant, a `0x22` read for every
//! identification / MWB / adaptation / coding DID (payloads from
//! [`mcd_db::synth`]), a `0x19 0x02` DTC list with a `0x19 0x06` freeze frame
//! each, the BV's fault clears, and the Basic Settings status DID. Sessions,
//! writes, Output Tests and routine start/stop are answered synthetically by
//! the adapter and need no entry.

use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

use clap::Parser;

use mcd_db::encode::hex_bytes;
use mcd_db::index::find_revision_tolerant;
use mcd_db::index::{BaseVariantIndex, McdIndex};
use mcd_db::model::{DidDef, EcuVariantPattern};
use mcd_db::routing;
use mcd_db::synth::synth_structure;

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Generate an interactive FakeCanAdapter fixture from MCD data"
)]
struct Args {
    /// Path to the MCD data — either a loose `MCD_Data_Output` directory
    /// or a packed `MCD_Data_Output.zip` (anything with a `.zip` extension
    /// is opened as an archive).
    #[arg(long)]
    mcd_root: PathBuf,
    /// Platform, e.g. VW37X.
    #[arg(long)]
    platform: String,
    /// Base variant, e.g. BV_EnginContrModul1UDS.
    #[arg(long)]
    bv: String,
    /// ECU variant short name, e.g. `EV_ECM...`.  When omitted, the first
    /// pattern found for the BV is used.
    #[arg(long)]
    ev: Option<String>,
    /// Output fixture path.  Default: `<ev>.can` in the working directory.
    #[arg(long)]
    out: Option<PathBuf>,
    /// How many DTCs to include in the `0x19 0x02` response.
    #[arg(long, default_value_t = 6)]
    dtc_count: usize,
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
    let idx = if args
        .mcd_root
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        McdIndex::open_zip(&args.mcd_root)?
    } else {
        McdIndex::scan(&args.mcd_root)?
    };

    let bv = idx.base_variant(&args.platform, &args.bv).ok_or_else(|| {
        format!(
            "unknown platform/BV '{}/{}'. Available platforms: {}",
            args.platform,
            args.bv,
            idx.platforms.keys().cloned().collect::<Vec<_>>().join(", ")
        )
    })?;

    // ── Resolve the ECU variant via the Patterns/ files ────────────────────
    let patterns = bv.load_patterns();
    if patterns.is_empty() {
        return Err(format!("no Patterns/ files for {}/{}", args.platform, args.bv).into());
    }
    let pattern = pick_pattern(&patterns, args.ev.as_deref())?;
    let ev = pattern.short_name.clone();
    let (file_id, file_ver) = match pattern.matching.first() {
        Some(m) => (m.odx_file_identifier.clone(), m.odx_file_version.clone()),
        None => {
            tracing::warn!(
                ev = %ev,
                "pattern has no matching_patterns — variant detection in the GUI may fail"
            );
            (ev.clone(), String::new())
        }
    };
    tracing::info!(ev = %ev, file_id = %file_id, file_ver = %file_ver, "selected ECU variant");

    // ── Resolve CAN addresses (same source the GUI uses) ───────────────────
    let addr = routing::RoutingCache::new().get(&idx.source, &args.platform, &args.bv);
    tracing::info!(
        tx = format!("0x{:X}", addr.tx),
        rx = format!("0x{:X}", addr.rx),
        "CAN addresses"
    );

    // ── Build the fixture body ─────────────────────────────────────────────
    let mut fx = Fixture::new(addr.tx, addr.rx);

    // The pattern's real values, so the GUI detects the same variant.
    fx.did(0xF19E, file_id.as_bytes());
    fx.did(0xF1A2, file_ver.as_bytes());

    // Emitted first: the first definition of a DID wins de-duplication.
    let bs_status = emit_basic_settings(&mut fx, bv, &ev);
    tracing::info!(bs_status, "emitted Basic Settings Status DID");

    let mut mwb_table = bv.load_bv_pids().transpose()?.unwrap_or_default();
    if let Some(r) = bv.load_ev_pids(&ev) {
        mwb_table = mwb_table.overlay(r?);
    }
    let mwb_count = emit_dids(&mut fx, mwb_table.dids.values());
    tracing::info!(mwb_count, "emitted MWB DIDs");

    let adapt_count = match bv.load_ev_adapts(&ev) {
        Some(r) => emit_dids(&mut fx, r?.iter()),
        None => 0,
    };
    let coding_count = match bv.load_ev_coding(&ev) {
        Some(r) => emit_dids(&mut fx, r?.iter()),
        None => 0,
    };
    tracing::info!(
        adapt_count,
        coding_count,
        "emitted adaptation / coding DIDs"
    );

    let mut id_count = 0;
    for record in mqb_modules::DATA_RECORDS {
        if fx.has(record.address) {
            continue;
        }
        fx.did(record.address, &sample_id_value(record));
        id_count += 1;
    }
    tracing::info!(id_count, "emitted identification DIDs");

    let dtc_count = emit_dtcs(&mut fx, bv, &ev, args.dtc_count)?;
    tracing::info!(dtc_count, "emitted DTCs");

    // The adapter synthesises `0x14` but not OBD mode `04`, so every clear
    // gets an entry.
    let clear_count = emit_clears(&mut fx, bv);
    tracing::info!(clear_count, "emitted fault clears");

    // ── Write it out ───────────────────────────────────────────────────────
    let out = args
        .out
        .clone()
        .unwrap_or_else(|| PathBuf::from(format!("{ev}.can")));
    let header = format!(
        "# Interactive FakeCanAdapter fixture — generated by gen-fixture\n\
         # platform={}  bv={}  ev={}\n\
         # odx_file_identifier={file_id}  odx_file_version={file_ver}\n\
         # CAN: tester->ECU 0x{:X}  ECU->tester 0x{:X}\n\
         # Select interface \"Fake\" in the GUI and point it at this file.\n\
         #\n\
         # mode: interactive\n\n",
        args.platform, args.bv, ev, addr.tx, addr.rx,
    );
    fs::write(&out, format!("{header}{}", fx.body))?;
    tracing::info!(path = %out.display(), lines = fx.entry_count, "fixture written");
    Ok(())
}

// ─── Fixture builder ────────────────────────────────────────────────────────

/// Accumulates `.can` fixture lines, de-duplicating DIDs.
struct Fixture {
    tx: u32,
    rx: u32,
    body: String,
    emitted: BTreeSet<u16>,
    entry_count: usize,
}

impl Fixture {
    fn new(tx: u32, rx: u32) -> Self {
        Fixture {
            tx,
            rx,
            body: String::new(),
            emitted: BTreeSet::new(),
            entry_count: 0,
        }
    }

    /// Whether a `0x22` read for `did` has already been emitted.
    fn has(&self, did: u16) -> bool {
        self.emitted.contains(&did)
    }

    /// Emit a `T 22 <did>` / `R 62 <did> <payload>` request/response pair.
    /// A DID already emitted is silently skipped — the first definition wins.
    fn did(&mut self, did: u16, payload: &[u8]) {
        if !self.emitted.insert(did) {
            return;
        }
        let [hi, lo] = did.to_be_bytes();
        self.request(&[0x22, hi, lo]);
        let mut resp = vec![0x62, hi, lo];
        resp.extend_from_slice(payload);
        self.response(&resp);
    }

    /// Emit a tester→ECU `T` line.
    fn request(&mut self, uds: &[u8]) {
        let line = fmt_line('T', self.tx, uds);
        self.body.push_str(&line);
        self.entry_count += 1;
    }

    /// Emit an ECU→tester `R` line.
    fn response(&mut self, uds: &[u8]) {
        let line = fmt_line('R', self.rx, uds);
        self.body.push_str(&line);
        self.entry_count += 1;
    }
}

fn fmt_line(dir: char, id: u32, uds: &[u8]) -> String {
    format!("{dir} {id:X} {}\n", hex_bytes(uds))
}

/// Emit a `0x22` pair for every DID in `defs`, synthesizing each payload.
fn emit_dids<'a>(fx: &mut Fixture, defs: impl Iterator<Item = &'a DidDef>) -> usize {
    let mut n = 0;
    for def in defs {
        let did = def.did_u16();
        if fx.has(did) {
            continue;
        }
        fx.did(did, &synth_structure(&def.structure));
        n += 1;
    }
    n
}

// ─── DTCs + freeze frames ───────────────────────────────────────────────────

fn emit_dtcs(
    fx: &mut Fixture,
    bv: &BaseVariantIndex,
    ev: &str,
    limit: usize,
) -> Result<usize, Box<dyn Error>> {
    let dtcs = match bv.load_ev_dtcs(ev) {
        Some(r) => r?,
        None => Vec::new(),
    };
    let chosen: Vec<_> = dtcs.into_iter().take(limit).collect();

    // 0x19 0x02 0xFF: availability mask, then (3-byte DTC, status) groups.
    // The wire DTC is the MCD `trouble_code` the GUI keys descriptions by.
    const STATUSES: [u8; 2] = [0x2F, 0x08]; // active / confirmed-only
    let mut resp = vec![0x59, 0x02, 0xFF];
    for (i, dtc) in chosen.iter().enumerate() {
        resp.extend_from_slice(&dtc_bytes(dtc.trouble_code));
        resp.push(STATUSES[i % STATUSES.len()]);
    }
    fx.request(&[0x19, 0x02, 0xFF]);
    fx.response(&resp);

    // 0x19 0x06 <DTC> 0xFF — one extended-data (freeze-frame) record each.
    let catalog = bv.load_freezeframe(Some(ev)).and_then(Result::ok);
    for (i, dtc) in chosen.iter().enumerate() {
        let dtc3 = dtc_bytes(dtc.trouble_code);
        let status = STATUSES[i % STATUSES.len()];

        // Pick a freeze-frame schema; fall back to a tiny zeroed record.
        let (record_id, ff_payload) = match catalog.as_ref().and_then(|c| c.records.first()) {
            Some(rec) => (
                rec.id_range().map_or(0x01, |(lo, _)| lo as u8),
                synth_structure(&rec.structure),
            ),
            None => (0x01, vec![0u8; 8]),
        };

        let mut resp = vec![0x59, 0x06];
        resp.extend_from_slice(&dtc3);
        resp.push(status);
        resp.push(record_id);
        resp.extend_from_slice(&ff_payload);

        fx.request(&[0x19, 0x06, dtc3[0], dtc3[1], dtc3[2], 0xFF]);
        fx.response(&resp);
    }

    Ok(chosen.len())
}

/// The 3-byte wire form of a 24-bit DTC.
fn dtc_bytes(trouble_code: u32) -> [u8; 3] {
    let [_, b1, b2, b3] = trouble_code.to_be_bytes();
    [b1, b2, b3]
}

// ─── Basic Settings ─────────────────────────────────────────────────────────

/// Emit a positive response for every fault clear in the BV's service catalog.
fn emit_clears(fx: &mut Fixture, bv: &BaseVariantIndex) -> usize {
    let Some(Ok(file)) = bv.load_services() else {
        return 0;
    };
    let clears = mcd_db::services::clear_requests(&file);
    for clear in &clears {
        fx.request(&clear.request);
        fx.response(&[clear.request[0] + 0x40]);
    }
    clears.len()
}

/// VW DID 0x0102 "Basic Settings Status" (the GUI polls it while a routine
/// runs; `tabs/basic_settings.rs`). Answered "finished" so one poll ends.
const BASIC_SETTING_STATUS_DID: u16 = 0x0102;

/// "Basic Settings Status" byte: bit 4 (`0x10`) = finished.
const BASIC_SETTING_FINISHED: u8 = 0x10;

/// Emit the status DID when the variant has any Basic Settings. Returns 1
/// when emitted, else 0.
fn emit_basic_settings(fx: &mut Fixture, bv: &BaseVariantIndex, ev: &str) -> usize {
    let file = match bv.load_ev_basic_settings(ev) {
        Some(Ok(f)) => f,
        Some(Err(e)) => {
            tracing::warn!("basic settings load failed: {e}");
            return 0;
        }
        None => return 0,
    };
    if file.routines.is_empty() {
        return 0;
    }
    fx.did(BASIC_SETTING_STATUS_DID, &[BASIC_SETTING_FINISHED]);
    1
}

// ─── Helpers ────────────────────────────────────────────────────────────────

/// Pick the requested EV pattern, or the first one when `wanted` is `None`.
/// Matching is revision-tolerant (a trailing `_NNN` is ignored).
fn pick_pattern<'a>(
    patterns: &'a [EcuVariantPattern],
    wanted: Option<&str>,
) -> Result<&'a EcuVariantPattern, Box<dyn Error>> {
    let Some(wanted) = wanted else {
        return Ok(&patterns[0]);
    };
    let names = patterns.iter().map(|p| p.short_name.as_str());
    if let Some(name) = find_revision_tolerant(names, wanted) {
        return Ok(patterns.iter().find(|p| p.short_name == name).unwrap());
    }
    Err(format!(
        "EV '{wanted}' not found. Available: {}",
        patterns
            .iter()
            .map(|p| p.short_name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    )
    .into())
}

/// A plausible identification-DID value for a [`mqb_modules::DataRecord`].
///
/// `parse_type == 0` records are textual (the GUI ASCII-decodes them);
/// everything else is shown as a raw hex dump, so a few zero bytes suffice.
fn sample_id_value(record: &mqb_modules::DataRecord) -> Vec<u8> {
    if record.parse_type != 0 {
        return vec![0x00, 0x00, 0x00, 0x00];
    }
    let text: &str = match record.address {
        0xF190 => "WVWZZZ3CZJE000000",    // VIN (17 chars)
        0xF187 => "5G0906259Q",           // VW spare part number
        0xF189 => "0001",                 // application software version
        0xF191 => "5G0906259",            // ECU hardware number
        0xF1A3 => "H05",                  // ECU hardware version
        0xF197 => "ENGINE SYSTEM",        // system name / engine type
        0xF1AD => "DLAA",                 // engine code letters
        0xF1AA => "VW",                   // workshop system name
        0xF18C => "VWX0000000000000",     // ECU serial number
        0xF17C => "00000000000000000000", // FAZIT identification string
        0xF1F4 => "BL_0001",              // boot loader identification
        0xF804 => "CALID00000000",        // calibration ID
        0xF17E => "0000",                 // production change number
        0xF1AB => "0001",                 // logical software block version
        _ => "0000",
    };
    text.as_bytes().to_vec()
}
