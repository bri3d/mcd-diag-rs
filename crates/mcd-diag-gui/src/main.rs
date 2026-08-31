//! mcd-diag-gui — iced 0.14 GUI for MCD-driven UDS diagnostics.
//!
//! Workflow:
//! 1. Pick the on-disk `MCD_Data_Output/` root.
//! 2. Pick a platform (VW37X / AU37X / …) and a BV (`BV_EnginContrModul1UDS`).
//! 3. Connect via panda / fake / J2534.
//! 4. Browse identification, DIDs, DTCs, adaptations, coding, basic settings,
//!    and output tests.
//!
//! Module layout: `state` (the model) + `message` + `update` (the reducer);
//! `view` (shell) + `widgets` (shared scaffolding) + `tabs::*` (per-tab view +
//! ops); `connect`, `fingerprint`, `transport` for cross-tab concerns.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod connect;
mod fingerprint;
mod message;
mod screen;
mod security;
mod state;
mod tabs;
mod trace;
mod transport;
mod update;
mod util;
mod view;
mod widgets;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use iced::{Element, Subscription, Task};
use mcd_db::McdIndex;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_stream::wrappers::UnboundedReceiverStream;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::Layer as _;

use message::Message;
use state::State;

/// File name of the packed data set the GUI auto-detects next to its exe.
const DATA_ZIP: &str = "MCD_Data_Output.zip";

/// The protocol trace's receiving end, parked between `main` and the
/// subscription that drains it.
static TRACE_RX: OnceLock<Mutex<Option<UnboundedReceiver<String>>>> = OnceLock::new();

fn main() -> iced::Result {
    let console = tracing_subscriber::EnvFilter::builder()
        .with_default_directive("mcd_diag_gui=info".parse().unwrap())
        .from_env_lossy()
        .add_directive("wgpu_core=warn".parse().unwrap())
        .add_directive("wgpu_hal=warn".parse().unwrap())
        .add_directive("naga=warn".parse().unwrap());
    // The pane's own filter, independent of `RUST_LOG` — the flash sequence's
    // step labels are `debug`.
    let pane = tracing_subscriber::EnvFilter::new("mcd_flash=debug,mcd_db=info");
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(console))
        .with(trace::Layer.with_filter(pane))
        .init();

    let _ = TRACE_RX.set(Mutex::new(Some(trace::init())));

    iced::application(boot, update_fn, view_fn)
        .title("MCD Diagnostics")
        .subscription(subscription)
        // Tall enough for the log pane under the tallest tab, but never taller
        // than the monitor — see `screen`.
        .window_size((screen::WIDTH, screen::default_height()))
        .run()
}

/// Build the initial state and, when a `MCD_Data_Output.zip` sits next to
/// the executable, kick off loading it — so the GUI comes up ready without
/// the user pointing at an MCD data directory.
fn boot() -> (State, Task<Message>) {
    let state = State::initial();
    let Some(zip) = detect_data_zip() else {
        return (state, Task::none());
    };
    let task = Task::future(async move {
        let result = tokio::task::spawn_blocking(move || McdIndex::open_zip(&zip))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| e.to_string()))
            .map(Arc::new);
        Message::IndexLoaded(result)
    });
    (state, task)
}

/// Look for `MCD_Data_Output.zip` next to the executable (the shipped
/// layout), then in the current directory and its `dist/` subdir (so
/// `just run` finds the file `just pack-data` writes to `dist/`).
fn detect_data_zip() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(DATA_ZIP));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join(DATA_ZIP));
        candidates.push(cwd.join("dist").join(DATA_ZIP));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn update_fn(state: &mut State, message: Message) -> Task<Message> {
    update::update(state, message)
}

fn view_fn(state: &State) -> Element<'_, Message> {
    view::view(state)
}

fn subscription(state: &State) -> Subscription<Message> {
    let polling = if state.polling_rid.is_some() {
        iced::time::every(std::time::Duration::from_millis(200)).map(|_| Message::PollRoutineTick)
    } else {
        Subscription::none()
    };
    Subscription::batch([polling, Subscription::run(trace_lines).map(Message::Trace)])
}

/// The protocol trace, as a stream. Built once by iced; a second call gets a
/// stream that ends immediately.
fn trace_lines() -> UnboundedReceiverStream<String> {
    let taken = TRACE_RX
        .get()
        .and_then(|slot| slot.lock().ok().and_then(|mut slot| slot.take()));
    UnboundedReceiverStream::new(match taken {
        Some(rx) => rx,
        None => tokio::sync::mpsc::unbounded_channel().1,
    })
}
