//! `mcd-pack-gui` — an iced 0.14 GUI that turns a raw MCD Projects directory
//! into the runtime ZIP(s) the diagnostics GUI reads.
//!
//! Workflow:
//! 1. Pick the MCD input directory (the folder holding `AU37X`, `VW38X`, …
//!    pool directories — or a single platform dir).
//! 2. Optionally pick a `TRANSLATEDTEXT.csv` so DTC long names are translated.
//! 3. Pick an output directory.
//! 4. Tick which ZIPs to build: postcard, JSON, or both.
//! 5. Click **Build** — the worker thread runs `mcd_extract::run_extract`
//!    into a temp staging dir, then `mcd_db::pack::pack_data` for each
//!    selected format, streaming progress back to the GUI.
//!
//! The same `pack_data` ZIP is what `mcd-diag-gui` auto-loads when placed
//! next to its executable.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod build;

use std::path::PathBuf;

use iced::widget::{
    button, checkbox, column, container, progress_bar, row, rule, scrollable, space, text,
    text_input,
};
use iced::{Alignment, Element, Length, Padding, Task};
use mimalloc::MiMalloc;

use build::{BuildOptions, JobMsg};

/// Per-thread heaps — the extract pipeline allocates heavily across threads,
/// and the Windows system allocator otherwise serialises them.  Same rationale
/// as the `mcd-extract` CLI and `pack-data`.
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::builder()
                .with_default_directive("mcd_pack_gui=info".parse().unwrap())
                .with_default_directive("mcd_extract=info".parse().unwrap())
                .with_default_directive("mcd_db=info".parse().unwrap())
                .from_env_lossy(),
        )
        .init();

    // Extract and pack both run on the global pool.
    tracing::info!(
        "worker pool: {}",
        mcd_db::topology::configure_global_pool(None)
    );

    iced::application(State::boot, update, view)
        .title("MCD Data Packager")
        .window_size((900.0_f32, 620.0_f32))
        .run()
}

// ───────────────────────────────── state ─────────────────────────────────────

#[derive(Default)]
struct State {
    mcd_input: String,
    translations: String,
    out_dir: String,

    build_postcard: bool,
    build_json: bool,

    running: bool,
    progress: ProgressView,
    last_summary: Option<String>,

    log: Vec<String>,
}

#[derive(Default, Clone)]
struct ProgressView {
    label: String,
    done: u64,
    total: u64,
}

impl State {
    fn boot() -> (Self, Task<Message>) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        (
            Self {
                out_dir: cwd.join("dist").to_string_lossy().into_owned(),
                build_postcard: true,
                build_json: false,
                ..Self::default()
            },
            Task::none(),
        )
    }

    fn log(&mut self, line: impl Into<String>) {
        let line = line.into();
        tracing::info!("{line}");
        self.log.push(line);
        if self.log.len() > 1000 {
            let cut = self.log.len() - 1000;
            self.log.drain(0..cut);
        }
    }

    fn ready_to_build(&self) -> bool {
        !self.running
            && !self.mcd_input.trim().is_empty()
            && !self.out_dir.trim().is_empty()
            && (self.build_postcard || self.build_json)
    }
}

// ──────────────────────────────── messages ───────────────────────────────────

#[derive(Debug, Clone)]
enum Message {
    McdInputChanged(String),
    BrowseMcdInput,
    McdInputPicked(Option<PathBuf>),

    TranslationsChanged(String),
    BrowseTranslations,
    TranslationsPicked(Option<PathBuf>),

    OutDirChanged(String),
    BrowseOutDir,
    OutDirPicked(Option<PathBuf>),

    TogglePostcard(bool),
    ToggleJson(bool),

    Build,
    Job(JobMsg),

    ClearLog,
}

// ──────────────────────────────── update ─────────────────────────────────────

fn update(state: &mut State, message: Message) -> Task<Message> {
    match message {
        Message::McdInputChanged(s) => state.mcd_input = s,
        Message::BrowseMcdInput => {
            return Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .set_title("Pick the MCD Projects directory")
                        .pick_folder()
                        .await
                        .map(|h| h.path().to_path_buf())
                },
                Message::McdInputPicked,
            );
        }
        Message::McdInputPicked(p) => {
            if let Some(p) = p {
                state.mcd_input = p.to_string_lossy().into_owned();
            }
        }

        Message::TranslationsChanged(s) => state.translations = s,
        Message::BrowseTranslations => {
            return Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .set_title("Pick TRANSLATEDTEXT.csv (optional)")
                        .add_filter("CSV", &["csv"])
                        .pick_file()
                        .await
                        .map(|h| h.path().to_path_buf())
                },
                Message::TranslationsPicked,
            );
        }
        Message::TranslationsPicked(p) => {
            if let Some(p) = p {
                state.translations = p.to_string_lossy().into_owned();
            }
        }

        Message::OutDirChanged(s) => state.out_dir = s,
        Message::BrowseOutDir => {
            return Task::perform(
                async {
                    rfd::AsyncFileDialog::new()
                        .set_title("Pick the output directory")
                        .pick_folder()
                        .await
                        .map(|h| h.path().to_path_buf())
                },
                Message::OutDirPicked,
            );
        }
        Message::OutDirPicked(p) => {
            if let Some(p) = p {
                state.out_dir = p.to_string_lossy().into_owned();
            }
        }

        Message::TogglePostcard(b) => state.build_postcard = b,
        Message::ToggleJson(b) => state.build_json = b,

        Message::Build => {
            if !state.ready_to_build() {
                return Task::none();
            }
            let opts = BuildOptions {
                input: PathBuf::from(state.mcd_input.trim()),
                translations: {
                    let t = state.translations.trim();
                    if t.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(t))
                    }
                },
                out_dir: PathBuf::from(state.out_dir.trim()),
                postcard: state.build_postcard,
                json: state.build_json,
            };
            state.log.clear();
            state.last_summary = None;
            state.progress = ProgressView {
                label: "starting…".into(),
                done: 0,
                total: 0,
            };
            state.running = true;
            state.log(format!(
                "Starting build: input={}, out={}, postcard={}, json={}",
                opts.input.display(),
                opts.out_dir.display(),
                opts.postcard,
                opts.json
            ));

            // Spawn the worker on a background thread; it emits JobMsg
            // updates which Iced will deliver as Message::Job(...) via the
            // streaming Task below.
            let stream = build::spawn(opts);
            return Task::stream(stream).map(Message::Job);
        }

        Message::Job(msg) => match msg {
            JobMsg::Log(line) => state.log(line),
            JobMsg::Progress { label, done, total } => {
                state.progress = ProgressView { label, done, total };
            }
            JobMsg::Done { ok, summary } => {
                state.running = false;
                state.last_summary = Some(summary.clone());
                state.log(if ok {
                    format!("OK — {summary}")
                } else {
                    format!("FAILED — {summary}")
                });
                state.progress.label = if ok { "done".into() } else { "failed".into() };
                state.progress.done = state.progress.total;
            }
        },

        Message::ClearLog => state.log.clear(),
    }
    Task::none()
}

// ───────────────────────────────── view ──────────────────────────────────────

fn view(state: &State) -> Element<'_, Message> {
    let path_row =
        |label: &str, value: &str, on_input: fn(String) -> Message, on_browse: Message| {
            row![
                text(label.to_string()).width(Length::Fixed(150.0)),
                text_input("", value).on_input(on_input).width(Length::Fill),
                button("Browse…").on_press(on_browse),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        };

    let inputs = column![
        path_row(
            "MCD Projects dir:",
            &state.mcd_input,
            Message::McdInputChanged,
            Message::BrowseMcdInput,
        ),
        path_row(
            "Translations CSV:",
            &state.translations,
            Message::TranslationsChanged,
            Message::BrowseTranslations,
        ),
        path_row(
            "Output dir:",
            &state.out_dir,
            Message::OutDirChanged,
            Message::BrowseOutDir,
        ),
    ]
    .spacing(8);

    let toggles = row![
        checkbox(state.build_postcard)
            .label("Postcard ZIP (compact, GUI auto-loads)")
            .on_toggle(Message::TogglePostcard),
        checkbox(state.build_json)
            .label("JSON ZIP (readable verbatim)")
            .on_toggle(Message::ToggleJson),
    ]
    .spacing(20)
    .align_y(Alignment::Center);

    let build_btn = if state.ready_to_build() {
        button(text("Build ZIP(s)").size(16))
            .padding(Padding::from([6, 16]))
            .on_press(Message::Build)
    } else {
        button(text("Build ZIP(s)").size(16)).padding(Padding::from([6, 16]))
    };

    let action_row = row![toggles, space::horizontal(), build_btn,]
        .spacing(20)
        .align_y(Alignment::Center);

    let progress_label = if state.running {
        if state.progress.total > 0 {
            format!(
                "{} ({}/{})",
                state.progress.label, state.progress.done, state.progress.total
            )
        } else {
            state.progress.label.clone()
        }
    } else if let Some(s) = &state.last_summary {
        s.clone()
    } else {
        "idle".into()
    };
    let bar_value = if state.progress.total == 0 {
        0.0
    } else {
        state.progress.done as f32 / state.progress.total as f32
    };
    let progress_block = column![
        text(progress_label).size(13),
        progress_bar(0.0..=1.0, bar_value),
    ]
    .spacing(4);

    let log_view = scrollable(
        column(
            state
                .log
                .iter()
                .map(|l| text(l).size(12).into())
                .collect::<Vec<_>>(),
        )
        .spacing(2),
    )
    .anchor_bottom()
    .height(Length::Fill);

    let log_header = row![
        text("Log").size(14),
        space::horizontal(),
        button("Clear log").on_press(Message::ClearLog),
    ]
    .align_y(Alignment::Center);

    container(
        column![
            text("MCD Data Packager").size(20),
            text(
                "Pick the raw MCD Projects directory, then click Build to produce \
                 MCD_Data_Output.zip — drop the result next to mcd-diag-gui.exe. \
                 Only UDS base variants are packed; legacy KWP/K-Line BVs are skipped.",
            )
            .size(12),
            rule::horizontal(1),
            inputs,
            action_row,
            rule::horizontal(1),
            progress_block,
            log_header,
            log_view,
        ]
        .spacing(10)
        .padding(12),
    )
    .into()
}
