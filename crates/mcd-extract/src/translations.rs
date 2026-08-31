//! Text-id translation, sourced from the `TRANSLATEDTEXT` table of the MCD
//! HSQLDB exported to CSV (`HSQLDB/.../TRANSLATEDTEXT.csv`).
//!
//! Two consumers:
//!
//! * DTC long names — [`Translations::translate`], which always yields a
//!   string (the raw description when the id has no row).
//! * Every other `long_name_id` in the database (`SFT…` module names, `IDE…`
//!   record names, `MAS…` value-table labels) — [`apply_translated_names`]
//!   walks a built section file and stamps a `translated_name` beside each
//!   `long_name_id`, which is what turns
//!   `Gateway_Component_List_Present_Node_0x76 = System present` into
//!   `Engine electronics = available`.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value as J;

use crate::error::{ExtractError, Result};

/// `TEXTID → TEXT` translation lookup.
pub struct Translations {
    map: HashMap<String, String>,
}

impl Translations {
    /// An empty table — every lookup falls back.
    pub fn empty() -> Translations {
        Translations {
            map: HashMap::new(),
        }
    }

    /// Load a `TRANSLATEDTEXT` CSV export (header row with `TEXTID` / `TEXT`).
    pub fn load_csv(path: &Path) -> Result<Translations> {
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(true)
            .from_path(path)
            .map_err(|e| ExtractError::parse(format!("open {}: {e}", path.display())))?;
        let headers = reader
            .headers()
            .map_err(|e| ExtractError::parse(format!("CSV headers: {e}")))?
            .clone();
        let col = |name: &str| {
            headers
                .iter()
                .position(|h| h.eq_ignore_ascii_case(name))
                .ok_or_else(|| ExtractError::parse(format!("CSV has no {name} column")))
        };
        let id_col = col("TEXTID")?;
        let text_col = col("TEXT")?;

        let mut map = HashMap::new();
        for record in reader.records() {
            let record = record.map_err(|e| ExtractError::parse(format!("CSV record: {e}")))?;
            if let (Some(id), Some(text)) = (record.get(id_col), record.get(text_col)) {
                map.insert(id.to_string(), text.to_string());
            }
        }
        Ok(Translations { map })
    }

    /// Resolve a DTC `LONG-NAME` to its translated text, falling back to
    /// `fallback` when the id is absent, untranslatable, or the catch-all
    /// `MAS00194` (which the Python tool treats as no translation).
    pub fn translate(&self, long_name: Option<&str>, fallback: &str) -> String {
        match long_name {
            None | Some(NO_TRANSLATION_ID) => fallback.to_string(),
            Some(id) => self
                .map
                .get(id)
                .cloned()
                .unwrap_or_else(|| fallback.to_string()),
        }
    }

    /// Resolve a `long_name_id` to its ODIS display text.
    ///
    /// `None` when the id is absent, is the catch-all `MAS00194`, or has no
    /// row — in every one of those cases the caller keeps the MCD engineering
    /// name instead. The stored text is occasionally an XML-wrapped fragment
    /// (`<?xml …?><String>a<BR/>b</String>`), so it is unwrapped to plain text
    /// before being returned.
    pub fn lookup(&self, long_name_id: Option<&str>) -> Option<String> {
        let id = long_name_id?;
        if id.is_empty() || id == NO_TRANSLATION_ID {
            return None;
        }
        let text = plain_text(self.map.get(id)?);
        (!text.is_empty()).then_some(text)
    }
}

/// The catch-all id MCD uses to mean "no translation" — see [`Translations::translate`].
const NO_TRANSLATION_ID: &str = "MAS00194";

/// Strip an XML/HTML wrapper from a `TRANSLATEDTEXT` row and collapse the
/// result to a single whitespace-separated line.
fn plain_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for c in raw.chars() {
        match c {
            '<' => in_tag = true,
            // A tag stands where a separator belongs — `a<BR/>b` is two lines,
            // not `ab` — so every tag leaves a space behind, collapsed below.
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if in_tag => {}
            c if c.is_whitespace() => out.push(' '),
            c => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Walk a built section file and stamp `translated_name` beside every
/// `long_name_id`.
///
/// Deliberately schema-agnostic: it matches on the *shape* (any JSON object
/// carrying a string `long_name_id`) rather than on which builder produced
/// the node, so DIDs, parameters, compu-scale entries and units all pick up
/// their ODIS name from one pass. Ids with no row are left alone — the
/// consumer falls back to the MCD `long_name` (see `Parameter::display_name`).
pub fn apply_translated_names(value: &mut J, translations: &Translations) {
    match value {
        J::Object(map) => {
            if let Some(name) = translations.lookup(map.get("long_name_id").and_then(J::as_str)) {
                map.insert("translated_name".into(), J::String(name));
            }
            for child in map.values_mut() {
                apply_translated_names(child, translations);
            }
        }
        J::Array(items) => {
            for item in items {
                apply_translated_names(item, translations);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn table() -> Translations {
        let mut map = HashMap::new();
        map.insert("SFT00001".to_string(), "Engine electronics".to_string());
        map.insert(
            "MAS00635".to_string(),
            "<?xml version=\"1.0\"?><String>available.<BR/>online</String>".to_string(),
        );
        map.insert(NO_TRANSLATION_ID.to_string(), "n/a".to_string());
        Translations { map }
    }

    #[test]
    fn lookup_unwraps_xml_and_ignores_the_catch_all() {
        let t = table();
        assert_eq!(
            t.lookup(Some("SFT00001")).as_deref(),
            Some("Engine electronics")
        );
        assert_eq!(
            t.lookup(Some("MAS00635")).as_deref(),
            Some("available. online")
        );
        assert_eq!(t.lookup(Some(NO_TRANSLATION_ID)), None);
        assert_eq!(t.lookup(Some("SFT99999")), None);
        assert_eq!(t.lookup(None), None);
    }

    #[test]
    fn apply_stamps_every_nested_long_name_id() {
        let mut v = json!({
            "long_name": "Gateway_Component_List_Present_Node_0x76",
            "long_name_id": "SFT00001",
            "dop": {
                "compu_scales": [
                    { "long_name": "System present", "long_name_id": "MAS00635" },
                    { "long_name": "System not present", "long_name_id": "SFT99999" }
                ]
            }
        });
        apply_translated_names(&mut v, &table());
        assert_eq!(v["translated_name"], json!("Engine electronics"));
        assert_eq!(
            v["dop"]["compu_scales"][0]["translated_name"],
            json!("available. online")
        );
        // An id with no row leaves the node untouched.
        assert!(v["dop"]["compu_scales"][1].get("translated_name").is_none());
    }
}
