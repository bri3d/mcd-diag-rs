//! Protocol trace — the UDS traffic, in the log pane.
//!
//! The release GUI is `windows_subsystem = "windows"`, so `tracing` output goes
//! nowhere. Two sources feed the pane instead:
//!
//! * [`Traced`], a [`TransportLayer`] wrapper reporting every PDU. It sits
//!   under the transport actor, so it covers every tab, and carries the
//!   [`Deadline`] each request is bounded by.
//! * [`Layer`], forwarding `mcd_flash` / `mcd_db` `tracing` events — the flash
//!   sequence's step labels and its best-effort warnings.
//!
//! `mcd_diag_gui`'s own events are not forwarded:
//! [`crate::state::State::log`] emits one per line it appends, which would loop.
//!
//! Lines go onto an unbounded channel that `main`'s subscription drains into
//! [`crate::message::Message::Trace`]. With no receiver the send just fails.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use automotive::isotp::TransportLayer;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tracing::field::{Field, Visit};
use tracing_subscriber::layer::Context;

static SINK: OnceLock<UnboundedSender<String>> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(true);

/// Create the trace channel. Call once; the receiver goes to the iced
/// subscription.
pub fn init() -> UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    let _ = SINK.set(tx);
    rx
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

fn emit(line: String) {
    if let Some(sink) = SINK.get() {
        let _ = sink.send(line);
    }
}

// ─── PDU formatting ─────────────────────────────────────────────────────────

/// Bytes of a PDU shown before it is elided.
const PREVIEW: usize = 24;

fn hex(bytes: &[u8]) -> String {
    let head = bytes.len().min(PREVIEW);
    let mut out = String::with_capacity(head * 3 + 16);
    for (i, b) in bytes[..head].iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&format!("{b:02X}"));
    }
    if bytes.len() > head {
        out.push_str(&format!(" … {} bytes", bytes.len()));
    }
    out
}

/// `TransferData` and its answer, past the first chunk of a block. Tracing
/// every chunk would flush the rest of the sequence out of the buffer. A
/// negative response is `0x7F`, so no refusal is suppressed.
fn is_bulk_transfer(pdu: &[u8]) -> bool {
    matches!(pdu, [0x36 | 0x76, counter, ..] if *counter != 0x01)
}

/// One PDU the tester sent.
pub fn tx(pdu: &[u8]) {
    if enabled() && !is_bulk_transfer(pdu) {
        emit(format!("→ {}", hex(pdu)));
    }
}

/// One PDU the ECU sent.
pub fn rx(pdu: &[u8]) {
    if enabled() && !is_bulk_transfer(pdu) {
        emit(format!("← {}", hex(pdu)));
    }
}

// ─── Transport wrapper ──────────────────────────────────────────────────────

/// Longest gap between two PDUs of one exchange, settable at runtime.
///
/// The underlying transport opens with a looser timeout than any command
/// needs, so this is what decides when to give up: a read fails fast, a flash
/// waits out an erase.
#[derive(Clone)]
pub struct Deadline(Arc<AtomicU64>);

impl Deadline {
    pub fn new(gap: Duration) -> Self {
        Self(Arc::new(AtomicU64::new(gap.as_millis() as u64)))
    }

    pub fn set(&self, gap: Duration) {
        self.0.store(gap.as_millis() as u64, Ordering::Relaxed);
    }

    pub fn get(&self) -> Duration {
        Duration::from_millis(self.0.load(Ordering::Relaxed))
    }
}

/// A [`TransportLayer`] that reports each PDU as it passes and bounds the wait
/// for the next one. `recv` traces on poll, not on subscription, so lines come
/// out in arrival order; the deadline is read per `recv`, and restarts on each
/// PDU, so a response-pending frame buys another interval.
pub struct Traced<'a, T: TransportLayer> {
    inner: &'a T,
    deadline: Deadline,
}

impl<'a, T: TransportLayer> Traced<'a, T> {
    pub fn new(inner: &'a T, deadline: Deadline) -> Self {
        Self { inner, deadline }
    }
}

impl<T: TransportLayer> TransportLayer for Traced<'_, T> {
    async fn send(&self, data: &[u8]) -> automotive::Result<()> {
        tx(data);
        // Bounded too: a multi-frame send waits on the ECU's flow control,
        // and the transport's own timeout is deliberately loose.
        tokio::time::timeout(self.deadline.get(), self.inner.send(data))
            .await
            .unwrap_or(Err(automotive::Error::Timeout))
    }

    fn recv(&self) -> impl automotive::Stream<Item = automotive::Result<Vec<u8>>> + Unpin + '_ {
        let traced = automotive::StreamExt::map(self.inner.recv(), |item| {
            if let Ok(pdu) = &item {
                rx(pdu);
            }
            item
        });
        let bounded = automotive::StreamExt::timeout(traced, self.deadline.get());
        Box::pin(automotive::StreamExt::map(bounded, |item| {
            item.unwrap_or(Err(automotive::Error::Timeout))
        }))
    }
}

// ─── tracing bridge ─────────────────────────────────────────────────────────

/// Targets whose events reach the log pane. See the module docs for why
/// `mcd_diag_gui` is not one.
const FORWARDED: [&str; 2] = ["mcd_flash", "mcd_db"];

/// Forwards `mcd_flash` / `mcd_db` events into the log pane.
pub struct Layer;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Layer {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        if !enabled() {
            return;
        }
        let meta = event.metadata();
        if !FORWARDED.iter().any(|t| meta.target().starts_with(t)) {
            return;
        }
        let mut message = Message::default();
        event.record(&mut message);
        let Some(text) = message.0 else { return };
        // Only warnings and errors are labelled; the rest are step names.
        emit(match *meta.level() {
            tracing::Level::WARN => format!("! {text}"),
            tracing::Level::ERROR => format!("!! {text}"),
            _ => format!("  {text}"),
        });
    }
}

/// Pulls the `message` field out of an event, ignoring its other fields.
#[derive(Default)]
struct Message(Option<String>);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" && self.0.is_none() {
            self.0 = Some(format!("{value:?}"));
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" && self.0.is_none() {
            self.0 = Some(value.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_chunk_of_a_download_is_traced() {
        assert!(!is_bulk_transfer(&[0x36, 0x01, 0xAA]));
        assert!(!is_bulk_transfer(&[0x76, 0x01]));
        assert!(is_bulk_transfer(&[0x36, 0x02, 0xAA]));
        assert!(is_bulk_transfer(&[0x76, 0x00]));
        // A refusal is never suppressed, whatever it refused.
        assert!(!is_bulk_transfer(&[0x7F, 0x36, 0x24]));
    }

    /// The one test that claims the global sink — `init` sets a `OnceLock`.
    #[test]
    fn lines_reach_the_channel() {
        let mut lines = init();
        tx(&[0x22, 0xF1, 0x90]);
        super::rx(&[0x62, 0xF1, 0x90, 0x01]);
        tx(&[0x36, 0x02, 0xFF]);
        assert_eq!(lines.try_recv().unwrap(), "\u{2192} 22 F1 90");
        assert_eq!(lines.try_recv().unwrap(), "\u{2190} 62 F1 90 01");
        assert!(lines.try_recv().is_err(), "the bulk chunk is suppressed");
    }

    #[test]
    fn a_long_pdu_is_elided_after_its_head() {
        assert_eq!(hex(&[0x22, 0xF1, 0x90]), "22 F1 90");
        let long = vec![0xAAu8; PREVIEW + 8];
        let shown = hex(&long);
        assert!(
            shown.ends_with(&format!("… {} bytes", PREVIEW + 8)),
            "{shown}"
        );
    }
}
