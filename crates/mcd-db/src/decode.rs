//! Section-file format dispatch.
//!
//! `mcd-extract` writes the MCD data set as JSON — readable, and stable for
//! third-party consumers.  `pack-data` transcodes that tree to a compact
//! binary [postcard](https://docs.rs/postcard) form for the runtime ZIP, for
//! smaller archives and faster loads.
//!
//! Every loader reads whichever form is on disk: a file whose name ends in
//! `.postcard` is decoded as postcard, anything else as JSON.  The schema
//! types in [`crate::model`] serialise to both formats from one definition
//! (see the `mcd-schema` crate docs), so dispatch is purely about picking
//! the right deserializer.

use std::borrow::Cow;
use std::path::Path;

use serde::de::DeserializeOwned;

/// Filename extension of a postcard-encoded section file.
pub const POSTCARD_EXT: &str = "postcard";

/// A section-file decode failure — either deserializer can be the source.
#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("postcard parse error: {0}")]
    Postcard(#[from] postcard::Error),
}

/// Failure to load one section file. Every section shares this — the only
/// ways a load fails are "could not read it" and "could not deserialise it".
#[derive(Debug, thiserror::Error)]
pub enum SectionError {
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("parse error in {path}: {source}")]
    Parse { path: String, source: DecodeError },
}

/// Decode section `bytes` into `T`; `label` picks the deserializer by
/// extension and names the file in any error.
pub fn parse<T: DeserializeOwned>(bytes: &[u8], label: &str) -> Result<T, SectionError> {
    decode(bytes, label).map_err(|source| SectionError::Parse {
        path: label.to_string(),
        source,
    })
}

/// Read and decode a section file from disk.
pub fn read_file<T: DeserializeOwned>(path: &Path) -> Result<T, SectionError> {
    let label = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|source| SectionError::Io {
        path: label.clone(),
        source,
    })?;
    parse(&bytes, &label)
}

/// Whether `label` names a postcard file (by its `.postcard` extension).
pub fn is_postcard(label: &str) -> bool {
    Path::new(label)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(POSTCARD_EXT))
}

/// Decode section `bytes` into `T`, dispatching on the extension of `label`:
/// `.postcard` → postcard, anything else → JSON.
///
/// JSON input is run through [`sanitise_nonfinite`] first — the MCD dump
/// contains raw `Infinity` / `NaN` tokens that strict JSON rejects.
pub fn decode<T: DeserializeOwned>(bytes: &[u8], label: &str) -> Result<T, DecodeError> {
    if is_postcard(label) {
        Ok(postcard::from_bytes(bytes)?)
    } else {
        Ok(serde_json::from_slice(&sanitise_nonfinite(bytes))?)
    }
}

/// Replace the non-finite float tokens Python's `json.dump(allow_nan=True)`
/// emits — `Infinity`, `-Infinity`, `NaN` — with `null`, which is valid JSON.
///
/// Some MCD DOPs carry an infinite `CLOSED` limit, and the extractor passes
/// the Python tokens straight through; strict JSON parsers (serde_json) reject
/// them outright.  The scan is string-aware — a literal `"Infinity"` inside a
/// JSON string is left untouched — and lazy: a clean document is returned
/// borrowed, with no copy.
pub fn sanitise_nonfinite(input: &[u8]) -> Cow<'_, [u8]> {
    let mut out: Vec<u8> = Vec::new();
    let mut dirty = false;
    let mut in_string = false;
    let mut i = 0;
    while i < input.len() {
        let b = input[i];

        // A non-finite token, only outside string literals.
        let token = if in_string {
            None
        } else {
            match b {
                b'-' if input[i..].starts_with(b"-Infinity") => Some(b"-Infinity".len()),
                b'I' if input[i..].starts_with(b"Infinity") => Some(b"Infinity".len()),
                b'N' if input[i..].starts_with(b"NaN") => Some(b"NaN".len()),
                _ => None,
            }
        };
        if let Some(len) = token {
            if !dirty {
                out.extend_from_slice(&input[..i]);
                dirty = true;
            }
            out.extend_from_slice(b"null");
            i += len;
            continue;
        }

        // Track string state so the next iteration knows where it stands.
        if in_string {
            if b == b'\\' {
                // An escape — copy the pair verbatim, it cannot end the string.
                if dirty {
                    out.push(b);
                    if let Some(&next) = input.get(i + 1) {
                        out.push(next);
                    }
                }
                i += 2;
                continue;
            }
            if b == b'"' {
                in_string = false;
            }
        } else if b == b'"' {
            in_string = true;
        }
        if dirty {
            out.push(b);
        }
        i += 1;
    }
    if dirty {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_dispatch() {
        assert!(is_postcard("PIDs/X/BV/MWB_BV_X.postcard"));
        assert!(is_postcard("routing.POSTCARD"));
        assert!(!is_postcard("PIDs/X/BV/MWB_BV_X.json"));
        assert!(!is_postcard("no-extension"));
    }

    #[test]
    fn sanitise_leaves_clean_json_borrowed() {
        let clean = br#"{"a": 1, "b": "Infinity is a word", "c": null}"#;
        assert!(matches!(sanitise_nonfinite(clean), Cow::Borrowed(_)));
    }

    #[test]
    fn sanitise_replaces_non_finite_values() {
        let dirty = br#"{"lo": -Infinity, "hi": Infinity, "x": NaN, "s": "NaN-in-string"}"#;
        let fixed = sanitise_nonfinite(dirty);
        let value: serde_json::Value = serde_json::from_slice(&fixed).unwrap();
        assert!(value["lo"].is_null());
        assert!(value["hi"].is_null());
        assert!(value["x"].is_null());
        // A token inside a string literal is untouched.
        assert_eq!(value["s"], "NaN-in-string");
    }

    #[test]
    fn sanitise_keeps_escaped_quotes_inside_strings() {
        // A `\"` must not end the string early — `Infinity` here stays a word.
        let dirty = br#"{"s": "a \" Infinity", "v": NaN}"#;
        let value: serde_json::Value = serde_json::from_slice(&sanitise_nonfinite(dirty)).unwrap();
        assert_eq!(value["s"], r#"a " Infinity"#);
        assert!(value["v"].is_null());
    }
}
