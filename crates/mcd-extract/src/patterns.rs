//! ECU-variant matching pattern extraction — the variant-identification
//! fingerprints.

use mcd_objects::Value;
use serde_json::{json, Value as J};

use crate::error::Result;
use crate::parse_dop::to_json;
use crate::project::Project;
use crate::traverse::{field, perr, req, SectionFile, VariantJob};

/// Extract the matching patterns of one ECU variant — `None` for the base
/// variant (which has no patterns) or a variant identified via KWP2000.
pub fn extract_variant(project: &Project, job: &VariantJob) -> Result<Option<SectionFile>> {
    if job.is_base {
        return Ok(None);
    }
    let reference = job
        .variant_reference
        .as_ref()
        .ok_or_else(|| perr("variant has no reference"))?;
    let ev = project.load_object_by_reference(reference)?;
    let ecu = req(&ev, "ecu")?;

    let mut patterns = Vec::new();
    for matching_pattern in req(&ev, "matching_patterns")?.as_list().unwrap_or(&[]) {
        let mut file_identifier = J::Null;
        let mut file_version = J::Null;
        let mut subsystem_part_number = J::Null;
        for param in req(matching_pattern, "matching_parameters")?
            .as_list()
            .unwrap_or(&[])
        {
            let object_id = field(req(param, "diag_com_primitive_ref")?, "attrib_obj_ref")
                .and_then(|a| field(a, "object_id"))
                .and_then(Value::as_str);
            match object_id {
                Some("DiagnServi_ReadDataByIdentASAMODXFileIdent") => {
                    file_identifier = to_json(req(param, "expected_value_string")?);
                }
                Some("DiagnServi_ReadDataByIdentASAMODXFileVersi") => {
                    file_version = to_json(req(param, "expected_value_string")?);
                }
                Some("DS_ReadDataByIdentSubsySpeciDiagnSpeciPartNumbe") => {
                    subsystem_part_number = to_json(req(param, "expected_value_string")?);
                }
                // A TesterPresent leg only asserts that the ECU answers at
                // all — it carries no identifying value. Patterns on some
                // China-market variants (VWC31CM) pair it with the ODX ident
                // reads; skipping it keeps those legs. A pattern left with no
                // identifier never matches, which `match_variant` guarantees
                // by excluding empty identifiers on both sides.
                Some("DiagnServi_TestePrese") => {}
                // KWP2000 variant identification — not a UDS pattern.
                Some("MB_Identification_Read")
                | Some("DCX_Identification_Read")
                | Some("ActiveDiagnosticInformation_Read") => return Ok(None),
                other => return Err(perr(format!("unknown matching parameter: {other:?}"))),
            }
        }
        patterns.push(json!({
            "odx_file_identifier": file_identifier,
            "odx_file_version": file_version,
            "subsystem_part_number": subsystem_part_number,
        }));
    }
    Ok(Some(SectionFile {
        name: format!("PAT_{}", job.variant_name),
        content: json!({
            "short_name": to_json(req(ecu, "short_name")?),
            "name": to_json(req(ecu, "long_name")?),
            "description": to_json(req(ecu, "description")?),
            "matching_patterns": patterns,
        }),
    }))
}
