//! DTC long-name translation, sourced from the `TRANSLATEDTEXT` table of the
//! MCD HSQLDB exported to CSV (`HSQLDB/.../TRANSLATEDTEXT.csv`).

use std::collections::HashMap;
use std::path::Path;

use crate::error::{ExtractError, Result};

/// `TEXTID → TEXT` translation lookup.
pub struct Translations {
    map: HashMap<String, String>,
}

impl Translations {
    /// An empty table — every lookup falls back.
    pub fn empty() -> Translations {
        Translations { map: HashMap::new() }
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
            None | Some("MAS00194") => fallback.to_string(),
            Some(id) => self.map.get(id).cloned().unwrap_or_else(|| fallback.to_string()),
        }
    }
}
