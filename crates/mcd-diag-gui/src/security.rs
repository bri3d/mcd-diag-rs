//! Adaptation / Coding / Basic-Settings SecurityAccess "login".
//!
//! This is the numeric MCD-style login (a 5-digit code), **not** the SA2
//! seed/key bytecode used for programming. The handshake is UDS 0x27 at
//! security level 0x03:
//!
//! 1. `27 03` requestSeed — the ECU returns a seed.
//! 2. `key = seed + code` — the seed is read as a big-endian unsigned
//!    integer, the numeric login code is added, and the sum is serialised
//!    back to the seed's byte width (wrapping, i.e. modulo `2^(8·len)`).
//! 3. `27 04` sendKey — the computed key.
//!
//! A login unlock is bound to the diagnostic session, and every transport
//! command opens its own session (see `transport`), so the unlock cannot
//! persist between commands. Instead the validated code is remembered in
//! [`State::login`](crate::state::State::login) and the handshake is re-run
//! inside the same session as each adaptation/coding write and basic-setting
//! routine start.

use iced::Task;

use crate::message::Message;
use crate::state::{LoginState, State, Status};

/// `0x27` requestSeed sub-function — security level 0x03.
pub const SEED_LEVEL: u8 = 0x03;

/// `0x27` sendKey sub-function — the even pair of [`SEED_LEVEL`].
pub const KEY_LEVEL: u8 = 0x04;

/// Compute the SecurityAccess key: `seed + code`.
///
/// The seed is interpreted as a big-endian unsigned integer; the numeric
/// login code is added; the sum is serialised back to the seed's byte width.
/// The addition wraps (the result is `(seed + code) mod 2^(8·seed.len()))`),
/// which is what carry-out of the top byte means for a fixed-width key.
pub fn compute_key(seed: &[u8], code: u32) -> Vec<u8> {
    let mut seed_val: u128 = 0;
    for &b in seed {
        seed_val = (seed_val << 8) | u128::from(b);
    }
    let key_val = seed_val.wrapping_add(u128::from(code));
    let full = key_val.to_be_bytes();
    // Keep the seed's width: take its low `seed.len()` bytes, big-endian.
    let n = seed.len().min(full.len());
    full[full.len() - n..].to_vec()
}

/// Parse the GUI's login-code field — a plain decimal number (usually five
/// digits). Blank or non-numeric input is an error.
pub fn parse_login_code(s: &str) -> Result<u32, String> {
    let t = s.trim();
    if t.is_empty() {
        return Err("enter a numeric login code".into());
    }
    t.parse::<u32>()
        .map_err(|_| format!("'{t}' is not a valid numeric login code"))
}

// ─── GUI ops ────────────────────────────────────────────────────────────────

/// "Log in" pressed — validate the code field, then run the 0x27 handshake
/// against the ECU so the user gets immediate accept/reject feedback.
pub fn login(state: &mut State) -> Task<Message> {
    let code = match parse_login_code(&state.login_code) {
        Ok(c) => c,
        Err(e) => {
            state.login = LoginState::Failed(e.clone());
            state.log(format!("Security login blocked: {e}"));
            return Task::none();
        }
    };
    let Some(handle) = state.session_handle.clone() else {
        state.login = LoginState::Failed("not connected".into());
        state.log("Security login blocked: not connected");
        return Task::none();
    };
    state.status = Status::LOGGING_IN;
    state.log(format!(
        "Security login — requestSeed 0x27 {SEED_LEVEL:02X}, sendKey for code {code}…"
    ));
    Task::future(async move {
        let result = handle.security_login(code).await;
        Message::SecurityLoginResult { code, result }
    })
}

/// Handle the result of the standalone login handshake. On success the code
/// is remembered so every subsequent write re-applies it.
pub fn handle_login_result(
    state: &mut State,
    code: u32,
    result: Result<(), String>,
) -> Task<Message> {
    state.status = Status::Connected;
    match result {
        Ok(()) => {
            state.login = LoginState::Active(code);
            state.log(format!(
                "Security login OK — code {code} accepted; it will be re-sent with each write"
            ));
        }
        Err(e) => {
            state.login = LoginState::Failed(e.clone());
            state.log(format!("Security login failed: {e}"));
        }
    }
    Task::none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_seed_plus_code() {
        // Zero seed → the key is just the code, in the seed's width.
        assert_eq!(compute_key(&[0, 0, 0, 0], 12345), [0x00, 0x00, 0x30, 0x39]);
        // Carry across a byte boundary.
        assert_eq!(
            compute_key(&[0x00, 0x00, 0xFF, 0xFF], 1),
            [0x00, 0x01, 0x00, 0x00]
        );
        // Carry-out of the top byte wraps.
        assert_eq!(
            compute_key(&[0xFF, 0xFF, 0xFF, 0xFF], 1),
            [0x00, 0x00, 0x00, 0x00]
        );
        // A 2-byte seed stays 2 bytes.
        assert_eq!(compute_key(&[0x12, 0x34], 0x1111), [0x23, 0x45]);
    }

    #[test]
    fn login_code_parsing() {
        assert_eq!(parse_login_code(" 20103 "), Ok(20103));
        assert!(parse_login_code("").is_err());
        assert!(parse_login_code("12a45").is_err());
    }
}
