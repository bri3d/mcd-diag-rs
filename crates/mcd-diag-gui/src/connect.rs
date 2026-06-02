//! Connect flow: bring up the transport actor, read identification, and load
//! the matching MCD database files. Triggered from the setup panel.

use std::path::PathBuf;
use std::sync::Arc;

use iced::Task;
use tokio::sync::oneshot;

use mqb_transport::Interface;

use mcd_db::index::BaseVariantIndex;
use mcd_db::mwb::Mwb;
use mcd_db::patterns::match_variant;
use mcd_db::routing::{CanAddresses, ECM_DEFAULTS};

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
    state.status = Status::Connecting;
    state.log(format!(
        "Connecting via {interface} to {} (tx=0x{:03X}, rx=0x{:03X}) …",
        bv.name, addr.tx, addr.rx
    ));

    // Store the handle now so subsequent ops can use it; the actor is spawned
    // in the task below (it needs a tokio runtime context). On a reconnect,
    // await the previous session's `transport_done` first so the new device
    // open can't race the old (blocking) J2534 teardown.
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
        let init = transport::spawn_actor(interface, addr, rx, teardown_done);
        Message::ConnectResult(do_connect(handle, init, bv).await)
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
            state.freeze_frames_for_dtc.clear();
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

fn build_interface(state: &State) -> Result<Interface, String> {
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
fn resolve_addresses(state: &State) -> CanAddresses {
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
    let freeze_frames = detected_ev
        .as_deref()
        .and_then(|ev| bv.load_ev_freezeframe(ev))
        .and_then(|r| match r {
            Ok(c) => Some(Arc::new(c)),
            Err(e) => {
                tracing::warn!("FF load failed: {e}");
                None
            }
        });

    Ok(ConnectOutcome {
        identification,
        detected_ev,
        mwb: Arc::new(mwb),
        basic_settings,
        output_tests,
        adapts,
        coding,
        freeze_frames,
    })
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
