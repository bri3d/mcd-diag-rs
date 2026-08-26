//! Semantic-tagged diagnostic services of one base variant.
//!
//! Emits `Services/<platform>/<BV>/SVC_<bv>`: the services resolved through
//! the layer stack ([`crate::layer_stack`]), each with the bytes to send.

use mcd_objects::Value;
use serde_json::{json, Value as J};

use crate::error::Result;
use crate::layer_stack::{resolve_services, ResolvedService};
use crate::parse_dop::parse_dop;
use crate::project::Project;
use crate::traverse::{field, req, SectionFile, VariantJob};

/// Semantics carried to the runtime.
const WANTED_SEMANTICS: &[&str] = &["FAULTCLEAR"];

/// Extract one base variant's service catalog. ECU-variant jobs produce
/// nothing: no ECU variant in the data declares a service of its own.
/// `protocol` is the extra layer-data stack `parse_dop` resolves against.
pub fn extract_variant(
    project: &Project,
    protocol: &[Value],
    job: &VariantJob,
) -> Result<Option<SectionFile>> {
    if !job.is_base {
        return Ok(None);
    }
    let bv_name = &job.bv_name;
    let layer = &job.base_layer;
    let layers = job.layers(protocol);

    let mut services = Vec::new();
    for resolved in resolve_services(project, layer, &job.bv_pool_id) {
        if !WANTED_SEMANTICS.contains(&resolved.semantic.as_str()) {
            continue;
        }
        match build_service(project, &layers, &resolved) {
            Ok(service) => services.push(service),
            Err(e) => tracing::warn!("{bv_name}: service {}: {e}", resolved.short_name),
        }
    }
    if services.is_empty() {
        return Ok(None);
    }
    // Physical before functional, then widest DTC group first: the group id
    // is the request's tail, so `14FFFFFF` sorts ahead of `14FFFF33`.
    services.sort_by(|a, b| {
        let key = |s: &J| {
            (
                s["addressing"].as_str() == Some("Functional"),
                std::cmp::Reverse(s["request_bytes"].as_str().unwrap_or("").to_string()),
            )
        };
        key(a).cmp(&key(b))
    });
    Ok(Some(SectionFile {
        name: format!("SVC_{bv_name}"),
        content: json!({ "bv_short_name": bv_name, "services": services }),
    }))
}

fn build_service(
    project: &Project,
    layers: &[Value],
    resolved: &ResolvedService,
) -> Result<J> {
    let service = project.load_object_by_reference(&resolved.reference)?;
    let diag_com = req(req(&service, "data_primitive")?, "diag_com_primitive")?;

    let request = project.load_object_by_reference(req(diag_com, "request_ref")?)?;
    let mut parameters = Vec::new();
    for param in field(&request, "request_parameters").and_then(Value::as_list).unwrap_or(&[]) {
        parameters.push(parse_dop(project, layers, param)?);
    }
    let byte_size = encoded_len(&parameters);
    let request_bytes = encode_constant(&parameters, byte_size);

    Ok(json!({
        "short_name": resolved.short_name,
        "long_name": field(diag_com, "long_name").map(to_j).unwrap_or(J::Null),
        "long_name_id": field(diag_com, "long_name_id").map(to_j).unwrap_or(J::Null),
        "semantic": field(diag_com, "semantic")
            .and_then(Value::as_str)
            .unwrap_or(&resolved.semantic),
        "addressing": addressing(&service),
        "source_layer": resolved.source_layer,
        "request": json!({
            "long_name": field(&request, "long_name").map(to_j).unwrap_or(J::Null),
            "description": J::Null,
            "byte_size": byte_size,
            "parameters": parameters,
        }),
        "request_bytes": request_bytes.map(hex),
    }))
}

/// `CP_RequestAddrMode`; omitted by MCD for the physical default.
fn addressing(service: &Value) -> &'static str {
    fn walk(v: &Value) -> Option<&str> {
        match v {
            Value::Obj(obj) => {
                if obj.get("short_name").and_then(Value::as_str) == Some("CP_RequestAddrMode") {
                    if let Some(mode) = obj
                        .get("default_mcd_value")
                        .and_then(Value::as_obj)
                        .and_then(|m| m.get("value"))
                        .and_then(Value::as_str)
                    {
                        return Some(mode);
                    }
                }
                obj.iter().find_map(|(_, child)| walk(child))
            }
            Value::List(list) => list.iter().find_map(walk),
            _ => None,
        }
    }
    match walk(service) {
        Some(m) if m.eq_ignore_ascii_case("functional") => "Functional",
        _ => "Physical",
    }
}

/// Total request length from the parameters' positions and widths.
fn encoded_len(parameters: &[J]) -> u32 {
    parameters
        .iter()
        .filter_map(|p| {
            let byte = p.get("byte_position")?.as_u64()? as u32;
            let bits = p.get("dop")?.get("bit_length")?.as_u64()? as u32;
            Some(byte + bits.div_ceil(8))
        })
        .max()
        .unwrap_or(0)
}

/// The request encoded from database constants and defaults. `None` if a
/// parameter needs a derived value, or is not whole bytes on a byte boundary.
fn encode_constant(parameters: &[J], byte_size: u32) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; byte_size as usize];
    for p in parameters {
        let byte = p.get("byte_position")?.as_u64()? as usize;
        let dop = p.get("dop")?;
        let bits = dop.get("bit_length")?.as_u64()? as u32;
        if p.get("bit_position").and_then(J::as_u64).unwrap_or(0) != 0 || !bits.is_multiple_of(8) {
            return None;
        }
        let coded = match p.get("parameter_type")?.as_str()? {
            "RESERVED" => 0,
            "CODED-CONST" => as_coded(scalar(p.get("constant")?)?)?,
            "VALUE" | "PHYS-CONST" => {
                let default = scalar(p.get("default_value").or_else(|| p.get("constant"))?)?;
                coded_for(dop, default)?
            }
            _ => return None,
        };
        let width = (bits / 8) as usize;
        if width > 8 || byte + width > buf.len() {
            return None;
        }
        buf[byte..byte + width]
            .copy_from_slice(&coded.to_be_bytes()[8 - width..]);
    }
    Some(buf)
}

/// A physical default's coded value: TEXTTABLE entries by label, IDENTICAL
/// values as-is. `None` for anything needing a formula.
fn coded_for(dop: &J, physical: &J) -> Option<u64> {
    match dop.get("compu_category").and_then(J::as_str) {
        Some("TEXTTABLE") => {
            let label = physical.as_str()?;
            dop.get("compu_scales")?
                .as_array()?
                .iter()
                .find(|s| s.get("long_name").and_then(J::as_str) == Some(label))?
                .get("lower_limit")
                .and_then(as_coded)
        }
        Some("IDENTICAL") | None => as_coded(physical),
        _ => None,
    }
}

/// A coded value as an integer; byte-field DOPs carry theirs as hex.
fn as_coded(v: &J) -> Option<u64> {
    match v {
        J::Number(n) => n.as_u64(),
        J::String(s) => u64::from_str_radix(s, 16).ok(),
        _ => None,
    }
}

/// Unwrap a `{ data_type, value }` MCD value.
fn scalar(wrapper: &J) -> Option<&J> {
    wrapper.get("value")
}

fn hex(bytes: Vec<u8>) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

fn to_j(v: &Value) -> J {
    crate::parse_dop::to_json(v)
}

