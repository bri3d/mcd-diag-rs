//! Fingerprint DID writes — the programmingDate (0xF199) and repair-shop
//! code (0xF198) MCD sends before a record write or a basic-setting routine.
//! Shared by the records and basic-settings tabs.

use mcd_db::encode::parse_hex;
use mcd_flash::FingerprintAttempt;

use mcd_db::encode::hex_bytes;

/// `repairShopCodeOrTesterSerialNumber` — the workshop code many ECUs
/// require before they accept a coding/adaptation change or a basic setting.
pub const FINGERPRINT_DID: u16 = 0xF198;

/// `programmingDate` — a 3-byte BCD `YY MM DD` stamp written alongside the
/// workshop code.
pub const PROGRAMMING_DATE_DID: u16 = 0xF199;

/// The VW fingerprint record: the BCD date followed by the workshop code,
/// nine bytes. Written in the programming session; eraseMemory is refused
/// until it is. `0xF199`/`0xF198` answer requestOutOfRange on an engine
/// controller.
pub const FLASH_FINGERPRINT_DID: u16 = 0xF15A;

/// Workshop code pre-seeded into the GUI so the fingerprint write works out
/// of the box; editable, clear the field to skip the 0xF198 write.
pub const DEFAULT_WORKSHOP_CODE: &str = "00 06 56 2C 00 42";

/// Build the prelude DID writes sent before a record write or basic-setting
/// routine: the programmingDate (today, BCD) always, then the workshop code
/// (0xF198) when non-blank. `Err` only on invalid workshop-code hex.
pub fn fingerprint_writes(workshop_code: &str) -> Result<Vec<(u16, Vec<u8>)>, String> {
    let mut writes = vec![(PROGRAMMING_DATE_DID, programming_date_bcd())];
    let trimmed = workshop_code.trim();
    if !trimmed.is_empty() {
        let bytes = parse_hex(trimmed).map_err(|e| format!("workshop code: {e}"))?;
        writes.push((FINGERPRINT_DID, bytes));
    }
    Ok(writes)
}

/// Fingerprint alternatives for a flash: the `0xF15A` record first, the
/// `0xF199` / `0xF198` pair as the fallback. `mcd_flash` takes the first the
/// ECU accepts. `Err` only on invalid workshop-code hex.
pub fn flash_fingerprint(workshop_code: &str) -> Result<Vec<FingerprintAttempt>, String> {
    let date = programming_date_bcd();
    let trimmed = workshop_code.trim();
    if trimmed.is_empty() {
        return Ok(vec![vec![(PROGRAMMING_DATE_DID, date)]]);
    }
    let code = parse_hex(trimmed).map_err(|e| format!("workshop code: {e}"))?;
    let mut vw = date.clone();
    vw.extend_from_slice(&code);
    Ok(vec![
        vec![(FLASH_FINGERPRINT_DID, vw)],
        vec![(PROGRAMMING_DATE_DID, date), (FINGERPRINT_DID, code)],
    ])
}

/// [`fingerprint_summary`] over the alternatives.
pub fn flash_fingerprint_summary(attempts: &[FingerprintAttempt]) -> String {
    attempts
        .iter()
        .map(|writes| fingerprint_summary(writes))
        .collect::<Vec<_>>()
        .join(", else ")
}

/// One-line `0xDID = hex …` summary of prelude DID writes, for the log and
/// the write-confirmation prompt.
pub fn fingerprint_summary(writes: &[(u16, Vec<u8>)]) -> String {
    writes
        .iter()
        .map(|(did, data)| format!("0x{did:04X} = {}", hex_bytes(data)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Today's date as the 3-byte BCD `YY MM DD` the programmingDate expects.
fn programming_date_bcd() -> Vec<u8> {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    let (year, month, day) = civil_from_days(days);
    let bcd = |n: i64| ((n / 10) << 4 | (n % 10)) as u8;
    vec![bcd(year.rem_euclid(100)), bcd(month), bcd(day)]
}

/// Gregorian `(year, month, day)` for a day count since the Unix epoch —
/// Howard Hinnant's `civil_from_days` algorithm.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // day-of-era [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // day-of-year [0, 365]
    let mp = (5 * doy + 2) / 153; // month, March-based [0, 11]
    let day = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_date_anchors() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        // 2022-11-06 — the programmingDate from the reference DQ250 capture.
        assert_eq!(civil_from_days(19302), (2022, 11, 6));
    }

    #[test]
    fn fingerprint_writes_layout() {
        // programmingDate first (3-byte BCD), then the workshop code.
        let w = fingerprint_writes("00 06 56 2C 00 42").unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].0, PROGRAMMING_DATE_DID);
        assert_eq!(w[0].1.len(), 3);
        assert_eq!(
            w[1],
            (FINGERPRINT_DID, vec![0x00, 0x06, 0x56, 0x2C, 0x00, 0x42])
        );
        // A blank workshop code still stamps the date — just no 0xF198.
        let date_only = fingerprint_writes("   ").unwrap();
        assert_eq!(date_only.len(), 1);
        assert_eq!(date_only[0].0, PROGRAMMING_DATE_DID);
        assert!(fingerprint_writes("not hex").is_err());
    }

    #[test]
    fn flash_fingerprint_tries_the_vw_record_first() {
        let attempts = flash_fingerprint("00 06 56 2C 00 42").unwrap();
        let [vw, iso] = attempts.as_slice() else {
            panic!("expected two alternatives, got {}", attempts.len());
        };
        // 0xF15A: 3-byte BCD date then the six-byte workshop code.
        let [(did, record)] = vw.as_slice() else {
            panic!("the VW attempt is one write");
        };
        assert_eq!(*did, FLASH_FINGERPRINT_DID);
        assert_eq!(record.len(), 9);
        assert_eq!(&record[3..], [0x00, 0x06, 0x56, 0x2C, 0x00, 0x42]);
        // The fallback is the pair, and both go out together.
        assert_eq!(iso.len(), 2);
        assert_eq!(iso[0].0, PROGRAMMING_DATE_DID);
        assert_eq!(iso[1].0, FINGERPRINT_DID);
        assert_eq!(iso[0].1, record[..3]);

        // No workshop code: nothing to build a 0xF15A record from, so the date
        // alone is the only attempt.
        let bare = flash_fingerprint("  ").unwrap();
        assert_eq!(
            bare,
            vec![vec![(PROGRAMMING_DATE_DID, record[..3].to_vec())]]
        );
        assert!(flash_fingerprint("not hex").is_err());
    }
}
