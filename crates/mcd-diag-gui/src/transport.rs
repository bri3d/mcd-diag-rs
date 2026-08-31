//! Long-running shared transport session.
//!
//! `IsoTPAdapter<'a>` borrows the `AsyncCanAdapter`, and `UDSClient<'a, T>`
//! borrows the transport — a self-referential graph that cannot live in the
//! GUI `State` struct. A single background actor task instead owns the live
//! transport for the connection's lifetime; GUI operations send [`Command`]s
//! over an mpsc channel, each carrying a `oneshot` reply sender. The actor
//! also serialises bus access — commands run strictly FIFO.

use std::collections::BTreeMap;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};

use automotive::can::{AsyncCanAdapter, Identifier};
use automotive::doip::{DoIpConfig, DoIpTransport};
use automotive::isotp::{IsoTPAdapter, IsoTPConfig};
use automotive::tp20::{Tp20Config, Tp20Transport};
use automotive::uds::{ReportType, RoutineControlType, ServiceIdentifier, UDSClient};
use automotive::TransportLayer;

use mqb_transport::{FakeCanAdapter, Interface};
use mcd_db::routing::{CanAddresses, Protocol};

use crate::message::RawDtcEntry;
use crate::security;

/// Command-channel depth.  The actor drains commands FIFO; 16 is ample
/// headroom for the 200 ms routine poll plus the odd interactive read.
const COMMAND_BUFFER: usize = 16;

/// DoIP response window. Wider than the 2 s CAN default: an Ethernet ECU
/// answers a routine or a long record read over the same socket, and a
/// short window would cut a slow module off mid-answer.
const DOIP_TIMEOUT: Duration = Duration::from_secs(5);
/// How long to listen for vehicle announcements after the broadcast request.
const DOIP_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(2);

/// Resolves once the actor has finished bringing the transport up: `Ok(())`
/// when the hardware is live, `Err(reason)` when initialisation failed.
pub type InitWaiter = oneshot::Receiver<Result<(), String>>;

/// A unit of UDS work for the session actor.  Every variant carries the
/// `oneshot` sender the actor replies on once the work completes.
pub enum Command {
    /// Read every identification record in `mqb_modules::DATA_RECORDS`.
    ReadIdentification(oneshot::Sender<Result<BTreeMap<String, String>, String>>),
    /// Read a single Data Identifier (UDS 0x22).
    ReadDid {
        did: u16,
        reply: oneshot::Sender<Result<Vec<u8>, String>>,
    },
    /// Read several Data Identifiers in one session (UDS 0x22).
    ReadDids {
        dids: Vec<u16>,
        reply: oneshot::Sender<Result<BTreeMap<u16, Vec<u8>>, String>>,
    },
    /// Read all stored DTCs (UDS 0x19 0x02 0xFF).
    ReadDtcs(oneshot::Sender<Result<Vec<RawDtcEntry>, String>>),
    /// Clear the fault memory with `request` — the bytes this base variant's
    /// service catalog supplies (see `mcd_db::services`).
    ClearDtcs {
        request: Vec<u8>,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Read a DTC's extended-data records (UDS 0x19 0x06).
    ReadFreezeFrame {
        dtc_24: u32,
        reply: oneshot::Sender<Result<Vec<u8>, String>>,
    },
    /// Routine Control (UDS 0x31) — Start / Stop / RequestResults.
    /// `login`, when `Some`, runs the 0x27 SecurityAccess handshake first;
    /// `fingerprint` is a list of `(DID, bytes)` writes sent next in the
    /// same session (programmingDate + repair-shop code before a Start).
    RoutineCall {
        sub: RoutineControlType,
        rid: u16,
        data: Option<Vec<u8>>,
        login: Option<u32>,
        fingerprint: Vec<(u16, Vec<u8>)>,
        reply: oneshot::Sender<Result<Option<Vec<u8>>, String>>,
    },
    /// Write a record (UDS 0x2E WriteDataByIdentifier). In the same session,
    /// preceded by the 0x27 SecurityAccess handshake (`login`, when `Some`)
    /// and then the `fingerprint` DID writes (programmingDate + workshop code).
    WriteRecord {
        login: Option<u32>,
        fingerprint: Vec<(u16, Vec<u8>)>,
        did: u16,
        data: Vec<u8>,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Input/Output Control by Identifier (UDS 0x2F) — an Output Test.
    /// `control_parameter` is `0x03` shortTermAdjustment (run the test) or
    /// `0x00` returnControlToECU (stop it); `control_state` is the encoded
    /// IO-control-data record (empty for returnControlToECU). When `login`
    /// is `Some`, the 0x27 SecurityAccess handshake runs first in the same
    /// session — some output tests are protected.
    IoControl {
        login: Option<u32>,
        did: u16,
        control_parameter: u8,
        control_state: Vec<u8>,
        reply: oneshot::Sender<Result<Vec<u8>, String>>,
    },
    /// SecurityAccess "login" (UDS 0x27, level 0x03) — request a seed and
    /// send `seed + code` as the key. A standalone validation step so the
    /// user gets immediate accept/reject feedback.
    SecurityLogin {
        code: u32,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

/// Cloneable handle to a live transport session.
///
/// Held in the GUI `State`; also cloned into each in-flight async op.  When
/// the last clone drops, the command channel closes, the actor's receive
/// loop ends, and the hardware is released.
#[derive(Clone)]
pub struct SessionHandle {
    tx: mpsc::Sender<Command>,
}

impl SessionHandle {
    /// Send a command to the actor and await its reply.
    ///
    /// `R` is the command's own result payload; the outer `Result` reports
    /// channel-level failures (actor gone, request dropped).
    async fn dispatch<R>(
        &self,
        make: impl FnOnce(oneshot::Sender<R>) -> Command,
    ) -> Result<R, String> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(make(reply))
            .await
            .map_err(|_| "transport session is closed".to_string())?;
        rx.await
            .map_err(|_| "transport session dropped the request".to_string())
    }

    pub async fn read_identification(&self) -> Result<BTreeMap<String, String>, String> {
        self.dispatch(Command::ReadIdentification).await?
    }

    pub async fn read_did(&self, did: u16) -> Result<Vec<u8>, String> {
        self.dispatch(|reply| Command::ReadDid { did, reply }).await?
    }

    /// Read several DIDs inside one diagnostic session.
    ///
    /// A DID the ECU refuses is left out of the map rather than failing the
    /// batch — the gateway installation list is a set of related tables, and
    /// a variant that omits one of them should still render the rest.
    pub async fn read_dids(&self, dids: Vec<u16>) -> Result<BTreeMap<u16, Vec<u8>>, String> {
        self.dispatch(|reply| Command::ReadDids { dids, reply }).await?
    }

    pub async fn read_dtcs(&self) -> Result<Vec<RawDtcEntry>, String> {
        self.dispatch(Command::ReadDtcs).await?
    }

    pub async fn clear_dtcs(&self, request: Vec<u8>) -> Result<(), String> {
        self.dispatch(|reply| Command::ClearDtcs { request, reply }).await?
    }

    pub async fn read_freeze_frame(&self, dtc_24: u32) -> Result<Vec<u8>, String> {
        self.dispatch(|reply| Command::ReadFreezeFrame { dtc_24, reply })
            .await?
    }

    /// Routine Control (UDS 0x31).  When `login` is `Some`, the 0x27
    /// SecurityAccess handshake runs first; then each `(DID, bytes)` in
    /// `fingerprint` is written, in order, in the same session — the
    /// programmingDate and repair-shop code a basic-setting routine wants.
    pub async fn routine_call(
        &self,
        sub: RoutineControlType,
        rid: u16,
        data: Option<Vec<u8>>,
        login: Option<u32>,
        fingerprint: Vec<(u16, Vec<u8>)>,
    ) -> Result<Option<Vec<u8>>, String> {
        self.dispatch(|reply| Command::RoutineCall { sub, rid, data, login, fingerprint, reply })
            .await?
    }

    /// Write `data` to record `did` (UDS 0x2E).  When `login` is `Some` the
    /// 0x27 SecurityAccess handshake runs first; then each DID in
    /// `fingerprint` is written, in order, in the same session.
    pub async fn write_record(
        &self,
        login: Option<u32>,
        fingerprint: Vec<(u16, Vec<u8>)>,
        did: u16,
        data: Vec<u8>,
    ) -> Result<(), String> {
        self.dispatch(|reply| Command::WriteRecord { login, fingerprint, did, data, reply })
            .await?
    }

    /// Run the standalone SecurityAccess "login" handshake (UDS 0x27, level
    /// 0x03) so the user can validate a numeric code before writing.
    pub async fn security_login(&self, code: u32) -> Result<(), String> {
        self.dispatch(|reply| Command::SecurityLogin { code, reply }).await?
    }

    /// Run or stop an Output Test (UDS 0x2F InputOutputControlByIdentifier).
    /// Returns the positive-response payload (the `<DID> <controlParam>`
    /// echo) on success. When `login` is `Some`, the 0x27 SecurityAccess
    /// handshake runs first in the same session.
    pub async fn io_control(
        &self,
        login: Option<u32>,
        did: u16,
        control_parameter: u8,
        control_state: Vec<u8>,
    ) -> Result<Vec<u8>, String> {
        self.dispatch(|reply| Command::IoControl {
            login,
            did,
            control_parameter,
            control_state,
            reply,
        })
        .await?
    }
}

/// Create the command channel.  The [`SessionHandle`] goes into the GUI
/// `State`; the receiver must be handed to [`spawn_actor`].
pub fn channel() -> (SessionHandle, mpsc::Receiver<Command>) {
    let (tx, rx) = mpsc::channel(COMMAND_BUFFER);
    (SessionHandle { tx }, rx)
}

/// Spawn the session actor on the current tokio runtime.
///
/// Must be called from within a tokio runtime context (i.e. inside an iced
/// `Task::future`).  The returned [`InitWaiter`] resolves once the transport
/// has come up or failed to.
///
/// `teardown_done` is signalled once the actor has fully released the
/// hardware — the *next* connect awaits it so a reconnect's device open can't
/// race this session's blocking teardown.
pub fn spawn_actor(
    interface: Interface,
    addr: CanAddresses,
    rx: mpsc::Receiver<Command>,
    teardown_done: oneshot::Sender<()>,
) -> InitWaiter {
    let (init_tx, init_rx) = oneshot::channel();
    tokio::spawn(actor(interface, addr, rx, init_tx, teardown_done));
    init_rx
}

/// Build an ISO-TP config for the given CAN-address pair.
///
/// 29-bit IDs are detected by the high bit, exactly as
/// `automotive::can::Identifier::from(u32)` already classifies them.
fn isotp_config_for_addresses(addr: CanAddresses) -> IsoTPConfig {
    let mut config =
        IsoTPConfig::new_from_tx_rx(0, Identifier::from(addr.tx), Identifier::from(addr.rx));
    config.timeout = Duration::from_secs(2);
    config
}

/// The session actor.
///
/// This is the **only** place that matches on [`Interface`] and builds a
/// transport.  Each branch constructs its adapter, reports the outcome on
/// `init`, then hands the live transport to the transport-agnostic
/// [`run_loop`].  J2534 teardown is pushed to a blocking thread because the
/// PassThru DLL's disconnect/close path blocks — and the actor **awaits**
/// that teardown so it doesn't return until the device is fully closed.
///
/// `teardown_done` fires when the actor returns; the next connect awaits it
/// before opening the hardware again.  Early `reject` exits skip the explicit
/// send, but dropping the sender wakes the receiver the same way.
async fn actor(
    interface: Interface,
    addr: CanAddresses,
    rx: mpsc::Receiver<Command>,
    init: oneshot::Sender<Result<(), String>>,
    teardown_done: oneshot::Sender<()>,
) {
    // DoIP is chosen by the interface, not by the base variant's protocol tag:
    // an Ethernet ECU is the same UDS base variant reached another way.
    match (&interface, addr.protocol) {
        (Interface::DoIp { .. }, _) => actor_doip(interface, addr, rx, init).await,
        (_, Protocol::Uds) => actor_uds(interface, addr, rx, init).await,
        (_, Protocol::Kwp2000Tp20) => actor_tp20(interface, addr, rx, init).await,
    }
    // Both paths fully release the hardware (the awaited J2534 `PassThruClose`
    // included) before returning; signal the next connect, parked on this.
    let _ = teardown_done.send(());
}

/// UDS over ISO-TP — the original transport path.
async fn actor_uds(
    interface: Interface,
    addr: CanAddresses,
    rx: mpsc::Receiver<Command>,
    init: oneshot::Sender<Result<(), String>>,
) {
    let config = isotp_config_for_addresses(addr);
    match interface {
        Interface::Fake(path) => {
            let fake = match FakeCanAdapter::new(path.as_path()) {
                Ok(f) => f,
                Err(e) => return reject(init, e.to_string()),
            };
            let adapter = AsyncCanAdapter::new(fake);
            let isotp = IsoTPAdapter::new(&adapter, config);
            let _ = init.send(Ok(()));
            run_loop(&isotp, rx).await;
        }
        Interface::Panda => {
            let bitrate_cfg = match automotive::can::bitrate::BitrateBuilder::new::<
                automotive::panda::Panda,
            >()
            .bitrate(500_000)
            .build()
            {
                Ok(c) => c,
                Err(e) => return reject(init, e.to_string()),
            };
            let panda = match automotive::panda::Panda::new(bitrate_cfg) {
                Ok(p) => p,
                Err(e) => return reject(init, e.to_string()),
            };
            let adapter = AsyncCanAdapter::new(panda);
            let isotp = IsoTPAdapter::new(&adapter, config);
            let _ = init.send(Ok(()));
            run_loop(&isotp, rx).await;
        }
        #[cfg(feature = "j2534")]
        Interface::J2534 {
            dll,
            bitrate,
            native_isotp,
        } => {
            let bitrate_cfg = match automotive::can::bitrate::BitrateBuilder::new::<
                automotive::j2534::J2534CanAdapter,
            >()
            .bitrate(bitrate)
            .build()
            {
                Ok(c) => c,
                Err(e) => return reject(init, e.to_string()),
            };
            if native_isotp {
                let transport = match automotive::j2534::J2534NativeIsoTpTransport::new(
                    dll.as_deref(),
                    bitrate_cfg,
                    config,
                ) {
                    Ok(t) => t,
                    Err(e) => return reject(init, e.to_string()),
                };
                let _ = init.send(Ok(()));
                run_loop(&transport, rx).await;
                // The J2534 DLL teardown path blocks — keep it off the
                // runtime, but *await* it: the device must be fully closed
                // before the actor returns, so a reconnect can reopen it
                // without racing this PassThruClose.
                let _ = tokio::task::spawn_blocking(move || drop(transport)).await;
            } else {
                let j = match automotive::j2534::J2534CanAdapter::new(dll.as_deref(), bitrate_cfg) {
                    Ok(j) => j,
                    Err(e) => return reject(init, e.to_string()),
                };
                let adapter = AsyncCanAdapter::new(j);
                let isotp = IsoTPAdapter::new(&adapter, config);
                let _ = init.send(Ok(()));
                run_loop(&isotp, rx).await;
                // Await the blocking teardown — see the native-ISO-TP branch.
                let _ = tokio::task::spawn_blocking(move || drop(adapter)).await;
            }
        }
        #[cfg(not(feature = "j2534"))]
        Interface::J2534 { .. } => reject(
            init,
            "J2534 support is not enabled (rebuild with `--features j2534`)".into(),
        ),
        Interface::SocketCan(_) => {
            reject(init, "SocketCAN not supported by this build".into())
        }
        // Routed to `actor_doip` by `actor`; here only for exhaustiveness.
        Interface::DoIp { .. } => reject(init, "DoIP is not an ISO-TP interface".into()),
    }
}

/// VW TP2.0 (KWP2000-on-CAN) — runs the UDS-compatible service set over a TP2.0
/// channel. The channel always uses raw CAN, so a J2534 interface opens a CAN
/// channel here regardless of its `native_isotp` flag.
async fn actor_tp20(
    interface: Interface,
    addr: CanAddresses,
    rx: mpsc::Receiver<Command>,
    init: oneshot::Sender<Result<(), String>>,
) {
    let Some(config) = tp20_config_for_addresses(addr) else {
        return reject(init, "TP2.0 base variant has no channel addressing".into());
    };
    let adapter = match build_can_adapter(&interface) {
        Ok(a) => a,
        Err(e) => return reject(init, e),
    };
    let transport = match Tp20Transport::open(adapter, config).await {
        Ok(t) => t,
        Err(e) => return reject(init, e.to_string()),
    };
    let _ = init.send(Ok(()));
    run_loop(&transport, rx).await;
    // Awaits the channel task — which sends the disconnect and drops the CAN
    // adapter (the J2534 `PassThruClose` runs here) — before returning.
    transport.shutdown().await;
}

/// UDS over DoIP — no CAN bus involved. The entity routes to the ECU's logical
/// address, which comes from the base variant's `CP_DoIPLogicalEcuAddress`.
async fn actor_doip(
    interface: Interface,
    addr: CanAddresses,
    rx: mpsc::Receiver<Command>,
    init: oneshot::Sender<Result<(), String>>,
) {
    let Interface::DoIp { host, port, local } = interface else {
        return reject(init, "not a DoIP interface".into());
    };
    let Some(doip) = addr.doip else {
        return reject(
            init,
            "this base variant has no DoIP logical address — its platform has no Ethernet \
             diagnostic stack, or the routing table predates DoIP extraction (re-run \
             `just package-data`)"
                .into(),
        );
    };
    let config = DoIpConfig {
        port,
        tester_address: doip.tester_address,
        timeout: DOIP_TIMEOUT,
        local_address: local,
        ..DoIpConfig::new(host, doip.ecu_address)
    };
    let transport = match DoIpTransport::open(config).await {
        Ok(t) => t,
        Err(e) => return reject(init, e.to_string()),
    };
    let _ = init.send(Ok(()));
    run_loop(&transport, rx).await;
    transport.shutdown().await;
}

/// Broadcast a DoIP vehicle identification request and report what answers.
pub async fn discover_doip() -> Result<Vec<crate::state::DoIpEntity>, String> {
    let found = automotive::doip::discover(DOIP_DISCOVERY_TIMEOUT)
        .await
        .map_err(|e| e.to_string())?;
    Ok(found
        .into_iter()
        .map(|a| crate::state::DoIpEntity {
            host: a.source.ip().to_string(),
            vin: a.vin,
            logical_address: a.logical_address,
            local: a.local,
        })
        .collect())
}

/// Build a raw-CAN [`AsyncCanAdapter`] for `interface`; the TP2.0 channel layers
/// on top. A J2534 interface always opens a raw CAN channel here.
fn build_can_adapter(interface: &Interface) -> std::result::Result<AsyncCanAdapter, String> {
    match interface {
        Interface::Fake(path) => FakeCanAdapter::new(path.as_path())
            .map(AsyncCanAdapter::new)
            .map_err(|e| e.to_string()),
        Interface::Panda => {
            let cfg = automotive::can::bitrate::BitrateBuilder::new::<automotive::panda::Panda>()
                .bitrate(500_000)
                .build()
                .map_err(|e| e.to_string())?;
            automotive::panda::Panda::new(cfg)
                .map(AsyncCanAdapter::new)
                .map_err(|e| e.to_string())
        }
        #[cfg(feature = "j2534")]
        Interface::J2534 { dll, bitrate, .. } => {
            let cfg = automotive::can::bitrate::BitrateBuilder::new::<
                automotive::j2534::J2534CanAdapter,
            >()
            .bitrate(*bitrate)
            .build()
            .map_err(|e| e.to_string())?;
            automotive::j2534::J2534CanAdapter::new(dll.as_deref(), cfg)
                .map(AsyncCanAdapter::new)
                .map_err(|e| e.to_string())
        }
        #[cfg(not(feature = "j2534"))]
        Interface::J2534 { .. } => {
            Err("J2534 support is not enabled (rebuild with `--features j2534`)".into())
        }
        Interface::SocketCan(_) => Err("SocketCAN not supported by this build".into()),
        Interface::DoIp { .. } => {
            Err("TP2.0 needs a CAN bus; DoIP has none — pick a CAN interface".into())
        }
    }
}

/// Build a [`Tp20Config`] from a routing entry's TP2.0 addressing.
fn tp20_config_for_addresses(addr: CanAddresses) -> Option<Tp20Config> {
    let tp = addr.tp20?;
    Some(Tp20Config {
        bus: 0,
        setup_id: tp.setup_id,
        dest: tp.dest,
        app_type: 0x01,
        ecu_tx_id: tp.ecu_tx_id,
        timeout: Duration::from_secs(2),
    })
}

/// Report a transport-initialisation failure and let the actor exit.
fn reject(init: oneshot::Sender<Result<(), String>>, msg: String) {
    let _ = init.send(Err(msg));
}

/// Transport-agnostic command loop.
///
/// Holds the live transport for the whole session and dispatches each
/// command to a UDS helper.  Exits when every [`SessionHandle`] has dropped
/// and the channel closes; the caller then tears the transport down.
async fn run_loop<T: TransportLayer>(transport: &T, mut rx: mpsc::Receiver<Command>) {
    while let Some(cmd) = rx.recv().await {
        match cmd {
            Command::ReadIdentification(reply) => {
                let _ = reply.send(uds_read_identification(transport).await);
            }
            Command::ReadDid { did, reply } => {
                let _ = reply.send(uds_read_did(transport, did).await);
            }
            Command::ReadDids { dids, reply } => {
                let _ = reply.send(uds_read_dids(transport, &dids).await);
            }
            Command::ReadDtcs(reply) => {
                let _ = reply.send(uds_read_dtcs(transport).await);
            }
            Command::ClearDtcs { request, reply } => {
                let _ = reply.send(uds_clear_dtcs(transport, &request).await);
            }
            Command::ReadFreezeFrame { dtc_24, reply } => {
                let _ = reply.send(uds_read_freeze_frame(transport, dtc_24).await);
            }
            Command::RoutineCall {
                sub,
                rid,
                data,
                login,
                fingerprint,
                reply,
            } => {
                let _ = reply
                    .send(uds_routine_call(transport, sub, rid, data, login, fingerprint).await);
            }
            Command::WriteRecord {
                login,
                fingerprint,
                did,
                data,
                reply,
            } => {
                let _ =
                    reply.send(uds_write_record(transport, login, fingerprint, did, &data).await);
            }
            Command::IoControl {
                login,
                did,
                control_parameter,
                control_state,
                reply,
            } => {
                let _ = reply.send(
                    uds_io_control(transport, login, did, control_parameter, &control_state)
                        .await,
                );
            }
            Command::SecurityLogin { code, reply } => {
                let _ = reply.send(uds_security_login(transport, code).await);
            }
        }
    }
}

// ─── UDS helpers ────────────────────────────────────────────────────────────
//
// Each helper opens the extended diagnostic session before its request.
// Re-opening per command is deliberate: the ECU drops back to the default
// session after its S3 timeout (~5 s idle), and `0x10 0x03` is a single
// cheap round-trip now that the transport itself is never rebuilt.

async fn uds_read_identification<T: TransportLayer>(
    transport: &T,
) -> Result<BTreeMap<String, String>, String> {
    let uds = UDSClient::new(transport);
    uds.diagnostic_session_control(0x03)
        .await
        .map_err(|e| e.to_string())?;

    // Per-DID failures are non-fatal — not every ECU exposes every record.
    let mut identification: BTreeMap<String, String> = BTreeMap::new();
    for record in mqb_modules::DATA_RECORDS {
        match uds.read_data_by_identifier(record.address).await {
            Ok(bytes) => {
                let value = if record.parse_type == 0 {
                    String::from_utf8_lossy(&bytes)
                        .trim_end_matches(char::from(0))
                        .trim()
                        .to_string()
                } else {
                    bytes
                        .iter()
                        .map(|b| format!("{b:02X}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                let key = if record.description.is_empty() {
                    format!("DID 0x{:04X}", record.address)
                } else {
                    record.description.to_string()
                };
                identification.insert(key, value);
            }
            Err(e) => {
                tracing::debug!("DID 0x{:04X} skipped: {e}", record.address);
            }
        }
    }
    Ok(identification)
}

async fn uds_read_did<T: TransportLayer>(transport: &T, did: u16) -> Result<Vec<u8>, String> {
    let uds = UDSClient::new(transport);
    uds.diagnostic_session_control(0x03)
        .await
        .map_err(|e| e.to_string())?;
    uds.read_data_by_identifier(did)
        .await
        .map_err(|e| e.to_string())
}

/// Read a batch of DIDs in one session. Per-DID failures are logged and
/// dropped; only failing to open the session fails the whole call.
async fn uds_read_dids<T: TransportLayer>(
    transport: &T,
    dids: &[u16],
) -> Result<BTreeMap<u16, Vec<u8>>, String> {
    let uds = UDSClient::new(transport);
    uds.diagnostic_session_control(0x03)
        .await
        .map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for &did in dids {
        match uds.read_data_by_identifier(did).await {
            Ok(bytes) => {
                out.insert(did, bytes);
            }
            Err(e) => tracing::debug!("DID 0x{did:04X} skipped: {e}"),
        }
    }
    Ok(out)
}

async fn uds_read_dtcs<T: TransportLayer>(transport: &T) -> Result<Vec<RawDtcEntry>, String> {
    let uds = UDSClient::new(transport);
    uds.diagnostic_session_control(0x03)
        .await
        .map_err(|e| e.to_string())?;
    // 0x19 0x02 0xFF — ReportDTCByStatusMask, mask = 0xFF (all statuses).
    let resp = uds
        .request(
            ServiceIdentifier::ReadDTCInformation as u8,
            Some(ReportType::ReportDTCByStatusMask as u8),
            Some(&[0xFF]),
        )
        .await
        .map_err(|e| e.to_string())?;
    if resp.is_empty() {
        return Ok(Vec::new());
    }
    // resp[0] is the dtc_status_availability_mask, followed by N*4 byte
    // groups (3-byte DTC + 1-byte status).
    let body = &resp[1..];
    let mut out = Vec::with_capacity(body.len() / 4);
    for chunk in body.chunks_exact(4) {
        let dtc_24 = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(RawDtcEntry {
            dtc_24,
            status: chunk[3],
        });
    }
    Ok(out)
}

/// Clear the fault memory. Which request applies — `14 FF FF FF`,
/// `14 FF FF 33` or OBD mode `04` — comes from the base variant's resolved
/// layer stack, so nothing is probed here.
async fn uds_clear_dtcs<T: TransportLayer>(transport: &T, request: &[u8]) -> Result<(), String> {
    let uds = UDSClient::new(transport);
    uds.diagnostic_session_control(0x03)
        .await
        .map_err(|e| e.to_string())?;
    send_clear(&uds, request).await
}

async fn send_clear<T: TransportLayer>(uds: &UDSClient<'_, T>, request: &[u8]) -> Result<(), String> {
    let (sid, data) = request.split_first().ok_or("empty clear request")?;
    uds.request(*sid, None, (!data.is_empty()).then_some(data))
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Send a functionally addressed clear on its own connection.
///
/// Not on the open session: a hardware ISO 15765 channel fixes its id pair at
/// open. The caller drops the session first and reconnects after.
pub async fn clear_dtcs_functional(
    interface: Interface,
    func_tx: u32,
    rx: u32,
    request: Vec<u8>,
) -> Result<(), String> {
    let mut config =
        IsoTPConfig::new_from_tx_rx(0, Identifier::from(func_tx), Identifier::from(rx));
    config.timeout = Duration::from_secs(2);

    match interface {
        // A DoIP entity routes by logical address; `func_tx` is a CAN id.
        Interface::DoIp { .. } => Err("DoIP has no functional CAN address; \
             this clear can only be sent over CAN"
            .into()),
        #[cfg(feature = "j2534")]
        Interface::J2534 { dll, bitrate, native_isotp: true } => {
            let bitrate_cfg = automotive::can::bitrate::BitrateBuilder::new::<
                automotive::j2534::J2534CanAdapter,
            >()
            .bitrate(bitrate)
            .build()
            .map_err(|e| e.to_string())?;
            let transport = automotive::j2534::J2534NativeIsoTpTransport::new(
                dll.as_deref(),
                bitrate_cfg,
                config,
            )
            .map_err(|e| e.to_string())?;
            let result = send_clear(&UDSClient::new(&transport), &request).await;
            let _ = tokio::task::spawn_blocking(move || drop(transport)).await;
            result
        }
        other => {
            let adapter = build_can_adapter(&other)?;
            let isotp = IsoTPAdapter::new(&adapter, config);
            let result = send_clear(&UDSClient::new(&isotp), &request).await;
            let _ = tokio::task::spawn_blocking(move || drop(adapter)).await;
            result
        }
    }
}

async fn uds_read_freeze_frame<T: TransportLayer>(
    transport: &T,
    dtc_24: u32,
) -> Result<Vec<u8>, String> {
    let uds = UDSClient::new(transport);
    uds.diagnostic_session_control(0x03)
        .await
        .map_err(|e| e.to_string())?;
    // 0x19 0x06 <DTC hi/mid/lo> 0xFF — reportDTCExtDataRecordByDTCNumber,
    // all records. (Sub-function 0x04 snapshot returns NRC 0x12 on VW ECUs.)
    let dtc = [
        ((dtc_24 >> 16) & 0xFF) as u8,
        ((dtc_24 >> 8) & 0xFF) as u8,
        (dtc_24 & 0xFF) as u8,
        0xFFu8,
    ];
    uds.request(
        ServiceIdentifier::ReadDTCInformation as u8,
        Some(0x06),
        Some(&dtc),
    )
    .await
    .map_err(|e| e.to_string())
}

async fn uds_routine_call<T: TransportLayer>(
    transport: &T,
    sub: RoutineControlType,
    rid: u16,
    data: Option<Vec<u8>>,
    login: Option<u32>,
    fingerprint: Vec<(u16, Vec<u8>)>,
) -> Result<Option<Vec<u8>>, String> {
    let uds = UDSClient::new(transport);
    uds.diagnostic_session_control(0x03)
        .await
        .map_err(|e| e.to_string())?;
    // SecurityAccess unlock first — it must happen in this session, and the
    // fingerprint writes below may themselves be protected.
    if let Some(code) = login {
        uds_security_access(&uds, code)
            .await
            .map_err(|e| format!("security login: {e}"))?;
    }
    // Best-effort fingerprint writes before the routine: a wrong-length or
    // unsupported 0xF199 / 0xF198 must not block a basic setting the ECU
    // would otherwise run, so a failure is logged, not propagated.
    for (fp_did, fp_data) in &fingerprint {
        if let Err(e) = uds.write_data_by_identifier(*fp_did, fp_data).await {
            tracing::warn!("fingerprint write (DID 0x{fp_did:04X}) failed, continuing: {e}");
        }
    }
    uds.routine_control(sub, rid, data.as_deref())
        .await
        .map_err(|e| e.to_string())
}

/// Write a record DID (UDS 0x2E).  Some ECUs reject a coding or adaptation
/// change unless the repair-shop code / fingerprint (DID 0xF198) was written
/// earlier in the same session, so `fingerprint` is sent first when present.
///
/// The fingerprint writes are best-effort: a wrong-length or unsupported
/// 0xF199 / 0xF198 is logged and skipped rather than aborting the real write
/// — if the ECU truly required it, the record write itself then fails with a
/// clear NRC the caller surfaces.
///
/// `UDSClient` already loops on NRC 0x78 (responsePending) internally — the
/// ECU commonly stalls a coding write that way (see the MCD trace) before
/// the final positive `0x6E` reply.
///
/// When `login` is `Some`, the 0x27 SecurityAccess handshake runs first —
/// the unlock is session-scoped, so it must be redone in the same session
/// as the write rather than relying on an earlier standalone login.
async fn uds_write_record<T: TransportLayer>(
    transport: &T,
    login: Option<u32>,
    fingerprint: Vec<(u16, Vec<u8>)>,
    did: u16,
    data: &[u8],
) -> Result<(), String> {
    let uds = UDSClient::new(transport);
    uds.diagnostic_session_control(0x03)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(code) = login {
        uds_security_access(&uds, code)
            .await
            .map_err(|e| format!("security login: {e}"))?;
    }
    for (fp_did, fp_data) in &fingerprint {
        if let Err(e) = uds.write_data_by_identifier(*fp_did, fp_data).await {
            tracing::warn!("fingerprint write (DID 0x{fp_did:04X}) failed, continuing: {e}");
        }
    }
    uds.write_data_by_identifier(did, data)
        .await
        .map_err(|e| format!("write (DID 0x{did:04X}) failed: {e}"))
}

/// Run or stop an Output Test via UDS 0x2F InputOutputControlByIdentifier.
///
/// The request is `2F <DID hi> <DID lo> <controlParameter> <controlState…>`.
/// `controlParameter` is `0x03` shortTermAdjustment to run the actuator
/// test, or `0x00` returnControlToECU to hand control back; the ECU echoes
/// `6F <DID> <controlParameter>` on success.  `UDSClient` already loops on
/// NRC 0x78 (responsePending) internally.
///
/// When `login` is `Some`, the 0x27 SecurityAccess handshake runs first —
/// the unlock is session-scoped, so it must be redone in the same session.
async fn uds_io_control<T: TransportLayer>(
    transport: &T,
    login: Option<u32>,
    did: u16,
    control_parameter: u8,
    control_state: &[u8],
) -> Result<Vec<u8>, String> {
    let uds = UDSClient::new(transport);
    uds.diagnostic_session_control(0x03)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(code) = login {
        uds_security_access(&uds, code)
            .await
            .map_err(|e| format!("security login: {e}"))?;
    }
    let mut data = Vec::with_capacity(3 + control_state.len());
    data.extend_from_slice(&did.to_be_bytes());
    data.push(control_parameter);
    data.extend_from_slice(control_state);
    uds.request(
        ServiceIdentifier::InputOutputControlByIdentifier as u8,
        None,
        Some(&data),
    )
    .await
    .map_err(|e| e.to_string())
}

/// Run the SecurityAccess "login" handshake on an already-open session:
/// request a seed (`0x27 0x03`), compute `key = seed + code` (see
/// [`security::compute_key`]), send it (`0x27 0x04`).
///
/// An all-zero seed means the ECU is already unlocked, so the sendKey step
/// is skipped. Errors carry the ECU's NRC — 0x35 invalidKey (wrong code),
/// 0x36 exceededNumberOfAttempts, 0x37 requiredTimeDelayNotExpired.
async fn uds_security_access<T: TransportLayer>(
    uds: &UDSClient<'_, T>,
    code: u32,
) -> Result<(), String> {
    let seed = uds
        .security_access(security::SEED_LEVEL, None)
        .await
        .map_err(|e| format!("requestSeed (0x27 {:02X}): {e}", security::SEED_LEVEL))?;
    if seed.iter().all(|&b| b == 0) {
        tracing::debug!("SecurityAccess: zero seed — ECU already unlocked");
        return Ok(());
    }
    let key = security::compute_key(&seed, code);
    uds.security_access(security::KEY_LEVEL, Some(&key))
        .await
        .map_err(|e| format!("sendKey (0x27 {:02X}): {e}", security::KEY_LEVEL))?;
    Ok(())
}

/// Standalone SecurityAccess login — opens an extended session, then runs
/// [`uds_security_access`] so the user can validate a numeric code on its
/// own. The unlock does not outlive this command's session; protected
/// writes redo the handshake via the `login` field of their own command.
async fn uds_security_login<T: TransportLayer>(transport: &T, code: u32) -> Result<(), String> {
    let uds = UDSClient::new(transport);
    uds.diagnostic_session_control(0x03)
        .await
        .map_err(|e| e.to_string())?;
    uds_security_access(&uds, code).await
}
