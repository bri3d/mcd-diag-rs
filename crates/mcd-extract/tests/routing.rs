//! Routing extraction against a real, locally-supplied MCD project tree.
//!
//! ```text
//! MCD_INPUT=../Input cargo test -p mcd-extract --release --test routing -- --ignored --nocapture
//! ```
//!
//! `#[ignore]`d and skipped when `MCD_INPUT` is unset or absent — no
//! proprietary data ships with the repo. What it checks is *self*-consistency
//! (no reference tree is diffed against): every UDS base variant yields a
//! plausible request/response pair, and the platform's logical links carry the
//! `SFT…` text ids the gateway installation list joins on.

use std::path::{Path, PathBuf};

use mcd_extract::{
    extract_doip_tester, extract_logical_links, extract_routing, Project, Translations,
};
use mcd_schema::Protocol;

/// The raw MCD project root, or `None` to skip.
fn input_root() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("MCD_INPUT")?);
    path.is_dir().then_some(path)
}

#[test]
#[ignore = "needs a locally-supplied MCD project tree; set MCD_INPUT"]
fn routing_and_links_extract_from_every_platform() {
    let Some(input) = input_root() else {
        eprintln!("SKIPPED: set MCD_INPUT to a raw MCD project root");
        return;
    };

    let mut platforms = 0usize;
    let mut uds_bvs = 0usize;
    let mut linked = 0usize;
    let mut doip_platforms = 0usize;
    let mut doip_bvs = 0usize;
    let mut problems: Vec<String> = Vec::new();

    for platform in sorted_dirs(&input) {
        if !platform.join("rt_index.xml").is_file() {
            continue;
        }
        platforms += 1;
        let plat = platform.file_name().unwrap().to_string_lossy().into_owned();
        let project = Project::open(&platform).expect("open project");
        // `None` on a CAN-only platform, which is most of them.
        let doip_tester = extract_doip_tester(&project);
        let mut doip_here = 0usize;

        for bv in bv_pools(&platform) {
            let pool_id = bv.file_stem().unwrap().to_string_lossy().into_owned();
            if !pool_id.ends_with("UDS.bv") {
                continue;
            }
            match extract_routing(&project, &pool_id, Protocol::Uds, doip_tester) {
                Ok(entry) => {
                    uds_bvs += 1;
                    let a = entry.addresses;
                    if a.tx == 0 || a.rx == 0 || a.tx == a.rx {
                        problems.push(format!(
                            "{plat}/{}: implausible addresses tx=0x{:X} rx=0x{:X}",
                            entry.bv_name, a.tx, a.rx
                        ));
                    }
                    if doip_tester.is_none() && a.doip.is_some() {
                        problems.push(format!(
                            "{plat}/{}: DoIP ECU address without a platform tester address",
                            entry.bv_name
                        ));
                    }
                    if let Some(d) = a.doip {
                        doip_here += 1;
                        if d.ecu_address == 0 || d.ecu_address == d.tester_address {
                            problems.push(format!(
                                "{plat}/{}: implausible DoIP address 0x{:04X} (tester 0x{:04X})",
                                entry.bv_name, d.ecu_address, d.tester_address
                            ));
                        }
                    }
                }
                Err(e) => problems.push(format!("{plat}/{pool_id}: {e}")),
            }
        }

        // A platform with an Ethernet protocol layer must address some ECU
        // over it, or the DoIP interface would have nothing to talk to.
        if doip_tester.is_some() {
            doip_platforms += 1;
            doip_bvs += doip_here;
            if doip_here == 0 {
                problems.push(format!("{plat}: DoIP tester address but no ECU addresses"));
            }
        }

        // Logical links: the `SFT000<hh>` ids are the gateway installation
        // list's join key, so a platform with none would silently break that
        // view.
        let links = extract_logical_links(&project, &Translations::empty())
            .unwrap_or_else(|e| panic!("{plat}: logical links: {e}"));
        let with_ids = links.values().filter(|l| l.long_name_id.is_some()).count();
        linked += with_ids;
        if with_ids == 0 {
            problems.push(format!("{plat}: no logical link carries a text id"));
        }
        // The gateway itself is address 19 — it must be one of them.
        if !links
            .values()
            .any(|l| l.long_name_id.as_deref() == Some("SFT00019"))
        {
            problems.push(format!(
                "{plat}: no logical link for the gateway (SFT00019)"
            ));
        }
    }

    eprintln!(
        "{platforms} platforms, {uds_bvs} UDS base variants, {linked} identified links, \
         {doip_bvs} DoIP-addressable base variants on {doip_platforms} platform(s)"
    );
    for p in problems.iter().take(40) {
        eprintln!("  {p}");
    }
    assert!(problems.is_empty(), "{} routing problem(s)", problems.len());
    assert!(uds_bvs > 0, "no UDS base variants found — wrong MCD_INPUT?");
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

fn bv_pools(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with(".bv.db"))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}
