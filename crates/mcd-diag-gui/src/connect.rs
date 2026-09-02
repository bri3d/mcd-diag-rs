//! Connect flow: bring up the transport actor, read identification, and load
//! the matching MCD database files. Triggered from the setup panel.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use iced::Task;
use tokio::sync::oneshot;

use mqb_transport::Interface;

use mcd_db::index::BaseVariantIndex;
use mcd_db::installation::{InstallationCatalog, NodeResolver};
use mcd_db::model::DidDef;
use mcd_db::mwb::Mwb;
use mcd_db::patterns::match_variant;
use mcd_db::routing::{load_routing, CanAddresses, ECM_DEFAULTS};

use crate::message::{ConnectOutcome, Message};
use crate::state::{InterfaceKind, State, Status};
use crate::transport::{self, InitWaiter, SessionHandle};

pub fn connect(state: &mut State) -> Task<Message> {
    let Some(bv) = state.current_bv().cloned() else {
        state.log("Connect: no BV selected");
        return Task::none();
    };
    let interface = match build_interface(state) {
        Ok(i) => i,
        Err(e) => {
            state.status = Status::Error(e.clone());
            state.log(format!("Connect: {e}"));
            return Task::none();
        }
    };
    // Resolve CAN addresses synchronously so they appear in the log line
    // below; the first scan is a brief file-system hit, cached afterwards.
    let addr = resolve_addresses(state);
    state.status = Status::CONNECTING;
    let route = match (&interface, addr.doip) {
        (Interface::DoIp { .. }, Some(d)) => {
            format!(
                "logical 0x{:04X} ← 0x{:04X}",
                d.ecu_address, d.tester_address
            )
        }
        (Interface::DoIp { .. }, None) => "no DoIP address".to_string(),
        _ => format!("tx=0x{:03X}, rx=0x{:03X}", addr.tx, addr.rx),
    };
    state.log(format!(
        "Connecting via {interface} to {} ({route}) …",
        bv.name
    ));

    // The node → base-variant resolver is a pure database step, but it needs
    // the platform's routing table, so it is built here where the index is in
    // hand and moved into the connect task.
    let resolver = state
        .index
        .as_ref()
        .zip(state.selected_platform.as_deref())
        .and_then(|(idx, plat)| load_routing(&idx.source, plat))
        .map(|table| Arc::new(NodeResolver::new(&table)));

    // Store the handle now so subsequent ops can use it; the actor is spawned
    // in the task below (it needs a tokio runtime context). On a reconnect,
    // await the previous session's `transport_done` first so the new device
    // open can't race the old (blocking) J2534 teardown.
    let stmin_us = state.stmin_us();
    let prev_done = state.transport_done.take();
    let (handle, rx) = transport::channel();
    let (teardown_done, teardown_signal) = oneshot::channel();
    state.session_handle = Some(handle.clone());
    state.transport_done = Some(teardown_signal);

    Task::future(async move {
        if let Some(prev_done) = prev_done {
            // `Err` just means the previous actor already finished — fine.
            let _ = prev_done.await;
        }
        let init = transport::spawn_actor(interface, addr, stmin_us, rx, teardown_done);
        Message::ConnectResult(do_connect(handle, init, bv, resolver).await)
    })
}

pub fn handle_connect_result(
    state: &mut State,
    result: Result<ConnectOutcome, String>,
) -> Task<Message> {
    match result {
        Ok(outcome) => {
            state.session.identification = outcome.identification;
            state.session.detected_ev = outcome.detected_ev.clone();
            state.session.mwb = Some(outcome.mwb.clone());
            state.session.dtcs = None;
            state.session.basic_settings = outcome.basic_settings.clone();
            state.session.output_tests = outcome.output_tests.clone();
            state.session.adapts = outcome.adapts.clone();
            state.session.coding = outcome.coding.clone();
            state.session.freeze_frames = outcome.freeze_frames.clone();
            state.session.installation = outcome.installation.clone();
            state.session.node_resolver = outcome.node_resolver.clone();
            state.session.clears = outcome.clears.clone();
            state.session.services = outcome.services.clone();
            // The staged plan belongs to the module that was connected.
            state.flash_candidates.clear();
            state.selected_flash = None;
            state.flash_confirm = false;
            state.flash_load_error = None;
            state.flash_run = crate::state::FlashRunState::Idle;
            state.clear_confirm = None;
            state.freeze_frames_for_dtc.clear();
            state.install_raw.clear();
            state.install_rows.clear();
            // The installation list is gateway-only: land on it when it is
            // there — it is the whole-vehicle view, and the reason to open the
            // gateway at all — and fall back to Identification otherwise, so a
            // reconnect to another module is never left on a tab that vanished.
            state.tab = if state.tab_available(crate::state::Tab::InstallationList) {
                crate::state::Tab::InstallationList
            } else if state.tab_available(state.tab) {
                state.tab
            } else {
                crate::state::Tab::Identification
            };
            state.status = Status::Connected;
            let bs_count = outcome
                .basic_settings
                .as_ref()
                .map(|f| f.routines.len())
                .unwrap_or(0);
            let ot_count = outcome
                .output_tests
                .as_ref()
                .map(|f| f.tests.len())
                .unwrap_or(0);
            let adapt_count = outcome.adapts.as_ref().map(|v| v.len()).unwrap_or(0);
            let coding_count = outcome.coding.as_ref().map(|v| v.len()).unwrap_or(0);
            let ff_count = outcome
                .freeze_frames
                .as_ref()
                .map(|f| f.records.len())
                .unwrap_or(0);
            state.log(format!(
                "Connected — {} identification fields, {} DIDs, {} adapts, {} coding, {} FF records, {} routines, {} output tests, EV={}",
                state.session.identification.len(),
                outcome.mwb.dids.len(),
                adapt_count,
                coding_count,
                ff_count,
                bs_count,
                ot_count,
                outcome.detected_ev.as_deref().unwrap_or("<unknown>")
            ));
            Task::none()
        }
        Err(e) => {
            // The actor failed to bring the transport up or exited; drop the
            // dead handle so the UI doesn't try to reuse it.
            state.session_handle = None;
            state.status = Status::Error(e.clone());
            state.log(format!("Connect failed: {e}"));
            Task::none()
        }
    }
}

pub fn build_interface(state: &State) -> Result<Interface, String> {
    match state.interface_kind {
        InterfaceKind::Panda => Ok(Interface::Panda),
        InterfaceKind::J2534 => Ok(Interface::J2534 {
            dll: (!state.j2534_dll_path.is_empty()).then(|| state.j2534_dll_path.clone()),
            bitrate: 500_000,
            native_isotp: false,
        }),
        InterfaceKind::J2534IsoTp => Ok(Interface::J2534 {
            dll: (!state.j2534_dll_path.is_empty()).then(|| state.j2534_dll_path.clone()),
            bitrate: 500_000,
            native_isotp: true,
        }),
        InterfaceKind::DoIp => {
            let host = state.doip_host.trim();
            if host.is_empty() {
                Err("DoIP interface needs an entity host — scan, or type one".into())
            } else {
                // The scan is the only thing that knows which NIC the entity
                // answered on, and on a host with several link-local
                // interfaces the routing table's pick is a coin flip. A
                // hand-typed host that no scan found leaves it to the routes.
                let bind = state
                    .doip_entities
                    .iter()
                    .find(|e| e.host == host)
                    .and_then(|e| e.local)
                    .map(|a| format!("@{a}"))
                    .unwrap_or_default();
                format!("doip:{host}{bind}").parse()
            }
        }
        InterfaceKind::Fake => {
            if state.fake_path.trim().is_empty() {
                Err("Fake interface needs a fixture path".into())
            } else {
                Ok(Interface::Fake(PathBuf::from(state.fake_path.clone())))
            }
        }
    }
}

/// Look up CAN addresses for a BV — prefers the extracted `Routing/` JSON,
/// then a live `Projects/` scan (directory sources only), then ECM defaults
/// (see `RoutingCache`).
pub fn resolve_addresses(state: &State) -> CanAddresses {
    let (Some(idx), Some(platform), Some(bv)) = (
        state.index.as_ref(),
        state.selected_platform.as_ref(),
        state.selected_bv.as_ref(),
    ) else {
        return ECM_DEFAULTS;
    };
    state.routing.get(&idx.source, platform, bv)
}

/// Wait for the transport actor to come up, read identification over it, then
/// load the matching MCD database files (a pure file-system step).
async fn do_connect(
    handle: SessionHandle,
    init: InitWaiter,
    bv: BaseVariantIndex,
    node_resolver: Option<Arc<NodeResolver>>,
) -> Result<ConnectOutcome, String> {
    init.await
        .map_err(|_| "transport actor exited before initialising".to_string())??;

    // Identification read — the only transport work connect performs.
    let identification = handle.read_identification().await?;

    // Variant detection — match ASAM/ODX File Identifier + Version.
    let file_id = identification
        .get("ASAM/ODX File Identifier")
        .cloned()
        .unwrap_or_default();
    let file_ver = identification
        .get("ASAM/ODX File Version")
        .cloned()
        .unwrap_or_default();

    let patterns = bv.load_patterns();
    let detected_ev = match_variant(&patterns, &file_id, &file_ver).map(|p| p.short_name.clone());

    let mwb = build_mwb(&bv, detected_ev.as_deref())?;
    let basic_settings = detected_ev
        .as_deref()
        .and_then(|ev| bv.load_ev_basic_settings(ev))
        .and_then(|r| match r {
            Ok(f) => Some(Arc::new(f)),
            Err(e) => {
                tracing::warn!("BS load failed: {e}");
                None
            }
        });
    let output_tests = detected_ev
        .as_deref()
        .and_then(|ev| bv.load_ev_output_tests(ev))
        .and_then(|r| match r {
            Ok(f) => Some(Arc::new(f)),
            Err(e) => {
                tracing::warn!("OT load failed: {e}");
                None
            }
        });
    let adapts = detected_ev
        .as_deref()
        .and_then(|ev| bv.load_ev_adapts(ev))
        .and_then(|r| match r {
            Ok(v) => Some(Arc::new(v)),
            Err(e) => {
                tracing::warn!("ADP load failed: {e}");
                None
            }
        });
    let coding = detected_ev
        .as_deref()
        .and_then(|ev| bv.load_ev_coding(ev))
        .and_then(|r| match r {
            Ok(v) => Some(Arc::new(v)),
            Err(e) => {
                tracing::warn!("VRC load failed: {e}");
                None
            }
        });
    // EV-then-BV: most ECU variants have no `FF_EV_*` file of their own and
    // inherit the base variant's freeze-frame definition (see
    // `load_freezeframe`).  Without the fallback, `0x19 0x06` responses from
    // e.g. any of the 800-odd VW37X engine variants decode to nothing at all.
    let freeze_frames = bv
        .load_freezeframe(detected_ev.as_deref())
        .and_then(|r| match r {
            Ok(c) => Some(Arc::new(c)),
            Err(e) => {
                tracing::warn!("FF load failed: {e}");
                None
            }
        });

    // Gateway-only: empty on every other module, which is how the GUI
    // decides whether to offer the Installation List tab.
    let installation = Some(Arc::new(build_installation_catalog(
        &mwb,
        adapts.as_deref(),
    )));

    // The resolved service catalog — a base-variant property, resolved at
    // extract time. The fault clears come out of it, and the Flash tab
    // encodes the whole programming sequence from it.
    let services = match bv.load_services() {
        Some(Ok(file)) => Some(Arc::new(file)),
        Some(Err(e)) => {
            tracing::warn!("services load failed: {e}");
            None
        }
        None => None,
    };
    let clears = services
        .as_deref()
        .map(mcd_db::services::clear_requests)
        .unwrap_or_default();

    Ok(ConnectOutcome {
        identification,
        detected_ev,
        mwb: Arc::new(mwb),
        basic_settings,
        output_tests,
        adapts,
        coding,
        freeze_frames,
        installation,
        node_resolver,
        clears,
        services,
    })
}

/// Build the gateway installation-list catalog from the connected ECU's
/// record definitions.
///
/// The measured-value table is searched first and the adaptation table
/// second: `0x04A3` ("specified installations") is an adaptation on most
/// gateway variants and a plain readable DID on some, and either way it is
/// read with `0x22`.
fn build_installation_catalog(mwb: &Mwb, adapts: Option<&Vec<DidDef>>) -> InstallationCatalog {
    let from_mwb: BTreeMap<u16, &DidDef> = mwb.dids.iter().map(|(did, def)| (*did, def)).collect();
    let from_adapts: BTreeMap<u16, &DidDef> = adapts
        .map(|v| v.iter().map(|def| (def.did_u16(), def)).collect())
        .unwrap_or_default();
    InstallationCatalog::build([&from_mwb, &from_adapts])
}

/// Load the BV measured-value table, then overlay the detected EV's table.
fn build_mwb(bv: &BaseVariantIndex, detected_ev: Option<&str>) -> Result<Mwb, String> {
    let mut combined = Mwb::default();
    if let Some(r) = bv.load_bv_pids() {
        combined = r.map_err(|e| e.to_string())?;
    }
    if let Some(ev) = detected_ev {
        if let Some(r) = bv.load_ev_pids(ev) {
            combined = combined.overlay(r.map_err(|e| e.to_string())?);
        }
    }
    Ok(combined)
}
