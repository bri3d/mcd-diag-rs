//! The whole sequence over a recording channel.
//!
//! Needs `MCD_FLASH_SERVICES` (see `sequence_build.rs`); skips without it.

use mcd_flash::{
    flash, ExecOptions, FlashContainer, FlashPlan, Progress, ServiceCatalog, UdsChannel,
    READINESS_CODE_NOT_RESET,
};
use mcd_schema::ServicesFile;

const LEGACY: &str = include_str!("fixtures/legacy.odx");

/// The keepalive, with the suppress-positive-response bit cleared.
const TESTER_PRESENT: &str = "3E00";

/// `27 12` plus the key the fixture's SA2 script yields for seed `0x1337`.
/// That script is a truncated one that shifts the seed left by one.
const SEND_KEY: &str = "27120000266E";

/// Answers every request positively and records what it was asked. Functional
/// requests are recorded with a `!` prefix so the order between the two
/// addressings is visible in one list.
struct Recorder {
    sent: Vec<Vec<u8>>,
    functional: Vec<Vec<u8>>,
    /// What the ECU reports as its spare part number.
    part_number: &'static str,
    /// Whether this channel has a bus-wide address at all.
    has_functional: bool,
    /// Precondition codes the next `checkProgrammingPreconditions` reports.
    /// Taken when read, so a re-check after the emissions clear comes back
    /// empty.
    preconditions: Vec<u8>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self {
            sent: Vec::new(),
            functional: Vec::new(),
            // Space-padded, as the ECU pads it.
            part_number: "1K0906259Q ",
            has_functional: true,
            preconditions: Vec::new(),
        }
    }
}

impl UdsChannel for Recorder {
    async fn request(&mut self, request: &[u8]) -> Result<Vec<u8>, mcd_flash::FlashError> {
        self.sent.push(request.to_vec());
        let sid = request[0];
        Ok(match sid {
            // 62 <did> <value> — the ident read.
            0x22 => {
                let mut r = vec![0x62, request[1], request[2]];
                r.extend_from_slice(self.part_number.as_bytes());
                r
            }
            // 67 <level> <seed> — a non-zero seed forces the key path.
            0x27 => vec![0x67, request[1], 0x00, 0x00, 0x13, 0x37],
            // 74 <lengthFormat> <maxNumberOfBlockLength>
            0x34 => vec![0x74, 0x20, 0x00, 0x06],
            // 71 01 <routine id> <unfulfilled preconditions…>
            0x31 => {
                let mut r = vec![0x71, request[1], request[2], request[3]];
                if request[2..4] == [0x02, 0x03] {
                    r.append(&mut self.preconditions);
                }
                r
            }
            _ => vec![sid + 0x40],
        })
    }

    async fn send_functional(&mut self, request: &[u8]) -> Result<(), mcd_flash::FlashError> {
        if !self.has_functional {
            return Err(mcd_flash::FlashError::NoFunctionalChannel);
        }
        self.functional.push(request.to_vec());
        Ok(())
    }

    async fn request_functional(
        &mut self,
        request: &[u8],
    ) -> Result<Vec<u8>, mcd_flash::FlashError> {
        if !self.has_functional {
            return Err(mcd_flash::FlashError::NoFunctionalChannel);
        }
        self.functional.push(request.to_vec());
        Ok(vec![request[0] + 0x40])
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    // The executor never yields to a reactor: the recorder's futures are all
    // immediately ready, so polling once is enough.
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    const VTABLE: RawWakerVTable =
        RawWakerVTable::new(|_| RawWaker::new(&(), &VTABLE), |_| {}, |_| {}, |_| {});
    let waker = unsafe { Waker::from_raw(RawWaker::new(&(), &VTABLE)) };
    let mut cx = Context::from_waker(&waker);
    let mut future = Box::pin(future);
    match future.as_mut().poll(&mut cx) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("future stalled: the recorder should never pend"),
    }
}

#[test]
fn drives_the_whole_sequence() {
    let Some(path) = std::env::var_os("MCD_FLASH_SERVICES") else {
        println!("SKIPPED: set MCD_FLASH_SERVICES to a SVC_*.json catalog");
        return;
    };
    let services: ServicesFile =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let plan = FlashPlan::build(&FlashContainer::parse(LEGACY).unwrap(), None).unwrap();

    let mut channel = Recorder::default();
    let mut seen = Vec::new();
    let options = ExecOptions {
        // Four bytes per TransferData, so the 8-byte data block splits in two.
        max_transfer_size: 4,
        fingerprint: vec![vec![(0xF199, vec![0x26, 0x08, 0x1F])]],
        ..ExecOptions::default()
    };
    block_on(flash(&mut channel, &plan, &services, &options, |p| {
        seen.push(p)
    }))
    .unwrap();

    let hex: Vec<String> = channel.sent.iter().map(hex::encode_upper).collect();
    let hex: Vec<&str> = hex.iter().map(String::as_str).collect();

    assert_eq!(
        hex,
        [
            // The container's IDENT-DESC names the service that reads the
            // expected spare part number: 22 F187.
            "22F187",
            // Check programming preconditions — in the extended session, and
            // before the programming session below. Both are what the ECU
            // refuses once it is already programming.
            "31010203",
            // Keepalive either side of the session switch, after
            // authentication, after the fingerprint and after each step.
            TESTER_PRESENT,
            // Only now the programming session.
            "1002",
            TESTER_PRESENT,
            // SecurityAccess: seed 0x00001337 through the container's script.
            "2711",
            SEND_KEY,
            TESTER_PRESENT,
            // The fingerprint, through the generic writeDataByIdentifier.
            "2EF19926081F",
            TESTER_PRESENT,
            // Driver block: no erase; download at address 0x30, 4 bytes, with
            // the driver's own dataFormatIdentifier of 0x00.
            "3400413000000004",
            "360101020304",
            "37",
            TESTER_PRESENT,
            // Erase block 1. LFID_EM is 0, so no size follows the address.
            "3101FF000101",
            TESTER_PRESENT,
            // Data block 1: 0xAA data format, 1-byte address, 4-byte size.
            "34AA41010001FE00",
            // Two chunks of four, the counter starting at 1.
            "3601E737536F",
            "3602231AF510",
            "37",
            // checkMemory: alfid 0x01, address, then the record's 2-byte
            // length and the record itself — signature then checksum.
            "3101020201010008AABBCCDDE3B4A48C",
            TESTER_PRESENT,
            // Check programming dependencies, then reboot into it.
            "3101FF01",
            "1101",
        ]
    );

    // Bus-wide, and symmetric: what goes off comes back on, communication
    // first. The order is ODIS's.
    let functional: Vec<String> = channel.functional.iter().map(hex::encode_upper).collect();
    assert_eq!(
        functional,
        [
            "8582FFFFFF", // ControlDTCSetting Off, suppress bit set
            "288101",     // CommunicationControl enableRx / disableTx
            "288001",     // CommunicationControl enableRxAndTx
            "8581FFFFFF", // ControlDTCSetting On
        ]
    );

    assert_eq!(seen.first(), Some(&Progress::CheckingIdents));
    assert_eq!(seen.last(), Some(&Progress::Complete));
    assert!(seen.contains(&Progress::Transferring {
        block: "DB_01DATA".to_owned(),
        sent: 8,
        total: 8,
    }));
    // The ECU's maxNumberOfBlockLength of 6 leaves 4 usable, matching the
    // caller's ceiling; both chunks are four bytes.
    assert!(seen.contains(&Progress::Erasing {
        block: "DB_01ERASEDATA".to_owned()
    }));
}

/// A channel with no bus-wide id — a hardware ISO 15765 channel, or DoIP —
/// still recovers from the readiness-code precondition, by sending mode $04 to
/// the module it is programming.
#[test]
fn the_emissions_clear_falls_back_to_the_physical_channel() {
    let Some(path) = std::env::var_os("MCD_FLASH_SERVICES") else {
        println!("SKIPPED: set MCD_FLASH_SERVICES to a SVC_*.json catalog");
        return;
    };
    let services: ServicesFile =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let readiness = ServiceCatalog::new(&services)
        .precondition_code(READINESS_CODE_NOT_RESET)
        .expect("the catalog names the readiness-code precondition") as u8;
    let plan = FlashPlan::build(&FlashContainer::parse(LEGACY).unwrap(), None).unwrap();

    let mut channel = Recorder {
        has_functional: false,
        preconditions: vec![readiness],
        ..Recorder::default()
    };
    block_on(flash(
        &mut channel,
        &plan,
        &services,
        &ExecOptions::default(),
        |_| {},
    ))
    .unwrap();

    let hex: Vec<String> = channel.sent.iter().map(hex::encode_upper).collect();
    assert!(
        channel.functional.is_empty(),
        "nothing addressable bus-wide"
    );
    let checks: Vec<usize> = hex
        .iter()
        .enumerate()
        .filter(|(_, h)| *h == "31010203")
        .map(|(i, _)| i)
        .collect();
    let clear = hex.iter().position(|h| h == "04").expect("mode $04 sent");
    assert_eq!(checks.len(), 2, "checked, cleared, re-checked: {hex:?}");
    assert!(checks[0] < clear && clear < checks[1], "{hex:?}");
}

#[test]
fn a_part_number_the_container_does_not_list_is_refused() {
    let Some(path) = std::env::var_os("MCD_FLASH_SERVICES") else {
        println!("SKIPPED: set MCD_FLASH_SERVICES to a SVC_*.json catalog");
        return;
    };
    let services: ServicesFile =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let plan = FlashPlan::build(&FlashContainer::parse(LEGACY).unwrap(), None).unwrap();

    let mut channel = Recorder {
        part_number: "5G0906259Q ",
        ..Recorder::default()
    };
    let err = block_on(flash(
        &mut channel,
        &plan,
        &services,
        &ExecOptions::default(),
        |_| {},
    ))
    .unwrap_err();
    assert!(
        matches!(err, mcd_flash::FlashError::IdentMismatch { .. }),
        "{err}"
    );
    // Nothing beyond the ident read was sent.
    assert_eq!(channel.sent.len(), 1);
}

#[test]
fn the_ident_check_can_be_turned_off() {
    let Some(path) = std::env::var_os("MCD_FLASH_SERVICES") else {
        println!("SKIPPED: set MCD_FLASH_SERVICES to a SVC_*.json catalog");
        return;
    };
    let services: ServicesFile =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let plan = FlashPlan::build(&FlashContainer::parse(LEGACY).unwrap(), None).unwrap();

    let mut channel = Recorder {
        part_number: "5G0906259Q ",
        ..Recorder::default()
    };
    let options = ExecOptions {
        check_idents: false,
        ..ExecOptions::default()
    };
    block_on(flash(&mut channel, &plan, &services, &options, |_| {})).unwrap();
    assert!(!channel.sent.iter().any(|r| r[0] == 0x22));
}
