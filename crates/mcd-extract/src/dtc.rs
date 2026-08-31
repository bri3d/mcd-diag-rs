//! DTC (UDS service 0x19 — Diagnostic Trouble Code) extraction.

use mcd_objects::{Object, Value};
use serde_json::{json, Value as J};

use crate::error::Result;
use crate::parse_dop::to_json;
use crate::project::Project;
use crate::translations::Translations;
use crate::traverse::{field, perr, req, SectionFile, VariantJob};

/// The fallback for any untranslatable DTC long name.
const NO_TRANSLATION: &str = "No translation database provided";

/// Extract every DTC-DOP of one variant — one output file per DTC-DOP, named
/// `<dtc_dop>_<variant>`.
pub fn extract_variant(
    project: &Project,
    job: &VariantJob,
    translations: &Translations,
) -> Result<Vec<SectionFile>> {
    let mut files = Vec::new();
    for dtc_dop in req(&job.variant_layer, "dtc_dops")?
        .as_list()
        .unwrap_or(&[])
    {
        let Some(dop_name) = dtc_dop.as_str() else {
            continue;
        };

        // The DTC-DOP reference carries no pool id — resolve it through the
        // variant's own layer data only.
        let mut reference = Object::new();
        reference.set("object_id", dop_name);
        reference.set("pool_id", Value::Null);
        let layers = [job.variant_layer.clone()];
        let dop = project.load_dop_without_pool_id(&layers, &Value::Obj(reference))?;

        let mut dtcs = Vec::new();
        for entry in req(&dop, "diag_trouble_codes_ref_map")?
            .as_list()
            .unwrap_or(&[])
        {
            let trouble_code = req(entry, "map_key")?
                .as_int()
                .ok_or_else(|| perr("DTC map_key not int"))?;
            let dtc = project.load_object_by_reference(req(entry, "reference")?)?;
            if field(&dtc, "trouble_code").and_then(Value::as_int) != Some(trouble_code) {
                return Err(perr("DTC trouble code does not match map key"));
            }
            let long_name = field(&dtc, "long_name").and_then(Value::as_str);
            dtcs.push(json!({
                "trouble_code": trouble_code,
                "dtc": to_json(req(&dtc, "trouble_code_text")?),
                "level": to_json(req(&dtc, "level")?),
                "raw_description": to_json(req(&dtc, "description")?),
                "translated_description": translations.translate(long_name, NO_TRANSLATION),
            }));
        }
        files.push(SectionFile {
            name: format!("{dop_name}_{}", job.variant_name),
            content: J::Array(dtcs),
        });
    }
    Ok(files)
}
