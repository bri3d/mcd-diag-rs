//! Section-file format dispatch: `.postcard` (what `pack-data` writes) is
//! decoded as [postcard](https://docs.rs/postcard), anything else as the JSON
//! `mcd-extract` writes. The [`crate::model`] types serialise to both.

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

/// Replace bare `Infinity` / `-Infinity` / `NaN` tokens (infinite DOP limits
/// in the dump) with `null`, which strict JSON accepts. String-aware, and a
/// clean document is returned borrowed.
pub fn sanitise_nonfinite(input: &[u8]) -> Cow<'_, [u8]> {
    // `copied` is how much of `input` is already in `out`; clean input is
    // never copied at all.
    let mut out: Vec<u8> = Vec::new();
    let mut copied = 0;
    let mut in_string = false;
    let mut i = 0;
    while i < input.len() {
        let b = input[i];
        if in_string {
            match b {
                // An escape pair cannot end the string.
                b'\\' => i += 1,
                b'"' => in_string = false,
                _ => {}
            }
            i += 1;
            continue;
        }
        let token = match b {
            b'"' => {
                in_string = true;
                None
            }
            b'-' if input[i..].starts_with(b"-Infinity") => Some(b"-Infinity".len()),
            b'I' if input[i..].starts_with(b"Infinity") => Some(b"Infinity".len()),
            b'N' if input[i..].starts_with(b"NaN") => Some(b"NaN".len()),
            _ => None,
        };
        if let Some(len) = token {
            out.extend_from_slice(&input[copied..i]);
            out.extend_from_slice(b"null");
            i += len;
            copied = i;
            continue;
        }
        i += 1;
    }
    if out.is_empty() {
        Cow::Borrowed(input)
    } else {
        out.extend_from_slice(&input[copied..]);
        Cow::Owned(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DidDef, Dtc};

    #[test]
    fn loads_one_real_adapt_entry() {
        let src = br#"[
          {
            "did": 3829,
            "long_name": "Recuperation",
            "long_name_id": "IDE08581",
            "description": null,
            "byte_position": null,
            "bit_position": 0,
            "structure": {
              "type": "STRUCTURE",
              "long_name": "Data Record: Calibration Data: Recuperation",
              "description": null,
              "byte_size": 1,
              "parameters": [
                { "type": "PARAMETER", "long_name": "Recuperation",
                  "byte_position": 0, "bit_position": 0, "parameter_type": "VALUE",
                  "default_value": null,
                  "dop": { "type": "DOP", "coded_base_data_type": "A_UINT32",
                           "diag_coded_type": "STANDARD-LENGTH-TYPE", "bit_length": 8,
                           "encoding": "NONE", "endianness": "big",
                           "physical_base_data_type": "A_UINT32",
                           "compu_category": "IDENTICAL" } }
              ]
            }
          }
        ]"#;
        let v: Vec<DidDef> = parse(src, "ADP_test.json").unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].did, 3829);
        assert_eq!(v[0].long_name.as_deref(), Some("Recuperation"));
        assert_eq!(v[0].structure.byte_size, Some(1));
        assert_eq!(v[0].structure.parameters.len(), 1);
    }

    #[test]
    fn loads_vw_coding_record() {
        let src = br#"[
          {
            "did": 1536,
            "long_name": "VW Coding Value",
            "long_name_id": "IDE00003",
            "description": null,
            "byte_position": null,
            "bit_position": 0,
            "structure": {
              "type": "STRUCTURE",
              "long_name": "VW Coding Value Textual",
              "description": null,
              "byte_size": 2,
              "parameters": [
                { "type": "PARAMETER", "long_name": "Vehicle_type",
                  "byte_position": 0, "bit_position": 0, "parameter_type": "VALUE",
                  "default_value": null,
                  "dop": { "type": "DOP", "coded_base_data_type": "A_UINT32",
                           "diag_coded_type": "STANDARD-LENGTH-TYPE", "bit_length": 8,
                           "encoding": "NONE", "endianness": "big",
                           "physical_base_data_type": "A_UINT32",
                           "compu_category": "IDENTICAL" } }
              ]
            }
          }
        ]"#;
        let v: Vec<DidDef> = parse(src, "VRC_test.json").unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].did, 1536);
        assert_eq!(v[0].long_name.as_deref(), Some("VW Coding Value"));
        assert_eq!(
            v[0].structure.parameters[0].long_name.as_deref(),
            Some("Vehicle_type")
        );
    }

    #[test]
    fn small_dtc_table() {
        let src = br#"[
          { "trouble_code": 2669, "dtc": "P012300", "level": 2,
            "raw_description": "Throttle high", "translated_description": "Throttle high" },
          { "trouble_code": 2670, "dtc": "P012200", "level": 2,
            "raw_description": "Throttle low", "translated_description": "Throttle low" }
        ]"#;
        let dtcs: Vec<Dtc> = parse(src, "test").unwrap();
        assert_eq!(dtcs.len(), 2);
        assert_eq!(dtcs[0].trouble_code, 2669);
        assert_eq!(dtcs[0].dtc, "P012300");
        assert_eq!(dtcs[1].dtc, "P012200");
    }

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

    #[test]
    fn sanitise_each_token_alone_and_at_end() {
        for (dirty, key) in [
            (&br#"{"a": Infinity}"#[..], "a"),
            (br#"{"b": -Infinity}"#, "b"),
            (br#"{"c": NaN}"#, "c"),
        ] {
            let fixed = sanitise_nonfinite(dirty);
            assert!(matches!(fixed, Cow::Owned(_)));
            let value: serde_json::Value = serde_json::from_slice(&fixed).unwrap();
            assert!(value[key].is_null(), "{key}");
        }
        // The tail after the last token is kept.
        let fixed = sanitise_nonfinite(br#"[NaN, NaN, 1, "x"]"#);
        assert_eq!(&*fixed, &br#"[null, null, 1, "x"]"#[..]);
    }
}
