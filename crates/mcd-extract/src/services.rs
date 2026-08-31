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

/// Semantics carried to the runtime: fault clearing, plus the programming
/// sequence — session control, security access, upload/download management,
/// routines, tester present, the ident reads a flash container's
/// `EXPECTED-IDENT`/`OWN-IDENT` are checked against, and the fingerprint
/// writes.
const WANTED_SEMANTICS: &[&str] = &[
    "FAULTCLEAR",
    "SESSION",
    "SECURITY",
    "DOWNLOAD",
    "UPLOAD",
    "ROUTINE",
    "TESTERPRESENT",
    "IDENTIFICATION",
    "STOREDDATAWRITE",
    "FLASHJOB",
];

/// Functional classes carried whatever a service's semantic.
///
/// `DiagnServi_TransData` and `DiagnServi_RequeTransExit` are untagged, so the
/// semantic filter alone would drop the two services that actually move the
/// data. Their functional class is what groups them with `RequeDownl`.
///
const WANTED_FUNCTIONAL_CLASSES: &[&str] = &["FunctClass_UploaDownlManag"];

/// Services carried by name whatever their semantic or functional class.
///
/// The flash's bus quieting and its closing reset. Their semantic `FUNCTION`
/// and class `FunctClass_DiagnAndCommuManag` are both too broad to allowlist,
/// and the class also holds `DiagnServi_CommuContr` / `DiagnServi_LinkContr`,
/// whose 7-bit TABLE-KEY sub-function the DOP parser rejects — one warning per
/// base variant for two services nothing uses.
const WANTED_NAMES: &[&str] = &[
    "DiagnServi_ContrDTCSetti",
    "DiagnServi_CommuContrEnablRxAndDisabTxNormaCommuMessa",
    "DiagnServi_CommuContrEnablRxAndTxNormaCommuMessa",
    "DiagnServi_ECUResetHardReset",
];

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
        match build_service(project, &layers, &resolved) {
            Ok(Some(service)) => services.push(service),
            Ok(None) => {}
            Err(e) => tracing::warn!("{bv_name}: service {}: {e}", resolved.short_name),
        }
    }
    if services.is_empty() {
        return Ok(None);
    }
    // Grouped by semantic, then physical before functional, then widest DTC
    // group first: the group id is the request's tail, so `14FFFFFF` sorts
    // ahead of `14FFFF33`. Consumers take the first entry of a semantic as its
    // default.
    services.sort_by(|a, b| {
        let key = |s: &J| {
            (
                s["semantic"].as_str().unwrap_or("").to_string(),
                s["addressing"].as_str() == Some("Functional"),
                std::cmp::Reverse(s["request_bytes"].as_str().unwrap_or("").to_string()),
                s["short_name"].as_str().unwrap_or("").to_string(),
            )
        };
        key(a).cmp(&key(b))
    });
    Ok(Some(SectionFile {
        name: format!("SVC_{bv_name}"),
        content: json!({ "bv_short_name": bv_name, "services": services }),
    }))
}

/// Builds one service, or `Ok(None)` when it is not carried to the runtime.
///
/// Dropped are MCD jobs — a job's request parameters are job inputs (`IPA_*`),
/// not a PDU, so it cannot be sent, and keeping them would let a consumer
/// picking "the SECURITY service" land on `SinglJob_SecurAcces` — and services
/// outside both [`WANTED_SEMANTICS`] and [`WANTED_FUNCTIONAL_CLASSES`].
fn build_service(
    project: &Project,
    layers: &[Value],
    resolved: &ResolvedService,
) -> Result<Option<J>> {
    let service = project.load_object_by_reference(&resolved.reference)?;
    if field(&service, "#OBJECT_TYPE").and_then(Value::as_str) != Some("MCD_DB_SERVICE") {
        return Ok(None);
    }
    let diag_com = req(req(&service, "data_primitive")?, "diag_com_primitive")?;

    let semantic = field(diag_com, "semantic")
        .and_then(Value::as_str)
        .unwrap_or(&resolved.semantic);
    if !WANTED_SEMANTICS.contains(&semantic)
        && !WANTED_NAMES.contains(&resolved.short_name.as_str())
        && !in_wanted_functional_class(diag_com)
    {
        return Ok(None);
    }

    let request = project.load_object_by_reference(req(diag_com, "request_ref")?)?;
    let mut parameters = Vec::new();
    for param in field(&request, "request_parameters")
        .and_then(Value::as_list)
        .unwrap_or(&[])
    {
        parameters.push(parse_dop(project, layers, param)?);
    }
    let byte_size = encoded_len(&parameters);
    let request_bytes = encode_constant(&parameters, byte_size);
    let pos_response = pos_response(project, layers, diag_com)?;

    Ok(Some(json!({
        "short_name": resolved.short_name,
        "long_name": field(diag_com, "long_name").map(to_j).unwrap_or(J::Null),
        "long_name_id": field(diag_com, "long_name_id").map(to_j).unwrap_or(J::Null),
        "semantic": semantic,
        "addressing": addressing(&service),
        "source_layer": resolved.source_layer,
        "request": json!({
            "long_name": field(&request, "long_name").map(to_j).unwrap_or(J::Null),
            "description": J::Null,
            "byte_size": byte_size,
            "parameters": parameters,
        }),
        "pos_response": pos_response,
        "request_bytes": request_bytes.map(hex),
    })))
}

/// The service's positive-response structure — the layout a consumer decodes a
/// reply against. Where several are listed the first is taken.
///
/// A response that fails to parse is dropped with a warning rather than
/// failing the service, which would take the request side with it.
fn pos_response(project: &Project, layers: &[Value], diag_com: &Value) -> Result<J> {
    let Some(entry) = field(diag_com, "positive_response_ref_collection")
        .and_then(Value::as_list)
        .and_then(|list| list.first())
    else {
        return Ok(J::Null);
    };
    let response = project.load_object_by_reference(req(entry, "reference")?)?;
    let mut parameters = Vec::new();
    for param in field(&response, "response_parameters")
        .and_then(Value::as_list)
        .unwrap_or(&[])
    {
        match parse_dop(project, layers, param) {
            Ok(p) => parameters.push(p),
            Err(e) => {
                let name = field(&response, "short_name")
                    .and_then(Value::as_str)
                    .unwrap_or("?");
                tracing::warn!("response {name}: {e}");
                return Ok(J::Null);
            }
        }
    }
    Ok(json!({
        "long_name": field(&response, "long_name").map(to_j).unwrap_or(J::Null),
        "description": J::Null,
        "byte_size": encoded_len(&parameters),
        "parameters": parameters,
    }))
}

/// Whether the service belongs to a functional class carried regardless of
/// semantic.
fn in_wanted_functional_class(diag_com: &Value) -> bool {
    field(diag_com, "functional_class_ref_collection")
        .and_then(Value::as_list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|entry| field(entry, "name").and_then(Value::as_str))
        .any(|name| WANTED_FUNCTIONAL_CLASSES.contains(&name))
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
/// parameter needs a derived value.
///
/// Sub-byte parameters OR into place at their bit position, so those sharing a
/// byte combine — a sub-function and the suppress-positive-response bit above
/// it, as every diagnostic-and-communication-management request has.
fn encode_constant(parameters: &[J], byte_size: u32) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; byte_size as usize];
    for p in parameters {
        let byte = p.get("byte_position")?.as_u64()? as usize;
        let dop = p.get("dop")?;
        let bits = dop.get("bit_length")?.as_u64()? as u32;
        let bit_position = p.get("bit_position").and_then(J::as_u64).unwrap_or(0) as u32;
        let coded = match p.get("parameter_type")?.as_str()? {
            "RESERVED" => 0,
            "CODED-CONST" => as_coded(scalar(p.get("constant")?)?)?,
            "VALUE" | "PHYS-CONST" => {
                let default = scalar(p.get("default_value").or_else(|| p.get("constant"))?)?;
                coded_for(dop, default)?
            }
            _ => return None,
        };
        if bits + bit_position > 64 {
            return None;
        }
        let mask = if bits == 64 {
            u64::MAX
        } else {
            (1 << bits) - 1
        };
        let shifted = (coded & mask) << bit_position;
        let width = (bits + bit_position).div_ceil(8) as usize;
        if byte + width > buf.len() {
            return None;
        }
        for (i, dst) in buf[byte..byte + width].iter_mut().enumerate() {
            *dst |= (shifted >> (8 * (width - 1 - i))) as u8;
        }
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
