//! `parse_dop` — recursively normalizes an MCD object graph into the JSON
//! `structure` tree. Output is a `serde_json::Value` built field-for-field in a
//! stable insertion order. Internal accessors and output formatters live in
//! [`helpers`].

mod helpers;

use mcd_objects::Value;
use serde_json::{json, Value as J};

use crate::error::Result;
use crate::project::Project;

pub(crate) use helpers::to_json;
use helpers::{
    bytes_hex, coeffs, field, fmt_f64, has, perr, polynomial_to_string, req, req_int, req_str,
    strip_e, strip_limit, JMap,
};

/// Build a `{data_type, value}` JSON object from an `MCDValue`, stripping the
/// `e` from the data type. Used for `default_value` / `constant`.
fn mcd_typed_value(mcd: &Value) -> Result<J> {
    let dt = req_str(mcd, "data_type")?;
    Ok(json!({ "data_type": strip_e(dt), "value": to_json(req(mcd, "value")?) }))
}

/// Extract a `{type, value}` JSON limit from a `DB_LIMIT` (or `Null`),
/// verifying the value's data type matches `expected` (without the `e`).
fn db_limit(limit: &Value, expected: &str, ctx: &str) -> Result<J> {
    if limit.is_null() {
        return Ok(json!({ "type": "INFINITE", "value": J::Null }));
    }
    let ty = strip_limit(req_str(limit, "limit_type")?);
    if ty == "INFINITE" {
        return Ok(json!({ "type": "INFINITE", "value": J::Null }));
    }
    let mcd = req(limit, "mcd_value")?;
    let dt = req_str(mcd, "data_type")?;
    if dt != format!("e{expected}") {
        return Err(perr(format!("{ctx}: limit data type {dt} != e{expected}")));
    }
    Ok(json!({ "type": ty, "value": to_json(req(mcd, "value")?) }))
}

/// The four `{coded,physical}_{lower,upper}_limit` JSON objects of a
/// COMPU-SCALE (used by LINEAR / SCALE-LINEAR / SCALE-RAT-FUNC).
fn compu_scale_limits(scale: &Value, coded: &str, physical: &str) -> Result<JMap> {
    let mut m = JMap::new();
    m.insert(
        "coded_lower_limit".into(),
        db_limit(
            req(scale, "lower_limit_as_coded_value")?,
            coded,
            "COMPU-SCALE coded LOWER-LIMIT",
        )?,
    );
    m.insert(
        "coded_upper_limit".into(),
        db_limit(
            req(scale, "upper_limit_as_coded_value")?,
            coded,
            "COMPU-SCALE coded UPPER-LIMIT",
        )?,
    );
    m.insert(
        "physical_lower_limit".into(),
        db_limit(
            req(scale, "lower_limit")?,
            physical,
            "COMPU-SCALE physical LOWER-LIMIT",
        )?,
    );
    m.insert(
        "physical_upper_limit".into(),
        db_limit(
            req(scale, "upper_limit")?,
            physical,
            "COMPU-SCALE physical UPPER-LIMIT",
        )?,
    );
    Ok(m)
}

/// `(offset, factor, divisor)` formatted for the LINEAR formula string —
/// integers when the coefficient lists are short.
fn linear_terms(numerator: &[f64], denominator: &[f64]) -> Result<(String, String, String)> {
    let (offset, factor) = match numerator.len() {
        2 => (fmt_f64(numerator[0]), fmt_f64(numerator[1])),
        1 => (fmt_f64(numerator[0]), "1".to_string()),
        0 => ("0".to_string(), "1".to_string()),
        n => return Err(perr(format!("unexpected numerator length {n}"))),
    };
    let divisor = match denominator.len() {
        0 => "1".to_string(),
        1 => fmt_f64(denominator[0]),
        n => {
            return Err(perr(format!(
                "denominator should have 0 or 1 values, has {n}"
            )))
        }
    };
    Ok((offset, factor, divisor))
}

/// Parse one MCD object into the normalized JSON `structure` form.
pub fn parse_dop(project: &Project, layers: &[Value], dop: &Value) -> Result<J> {
    let object_type = req_str(dop, "#OBJECT_TYPE")?;
    let mut out = JMap::new();

    match object_type {
        // MATCHING-REQUEST-PARAM is a parameter object like the others; its
        // extra fields are read in the `eMATCHING_REQUEST_PARAM` arm below.
        "MCD_DB_PARAMETER" | "MCD_DB_PARAMETER_SIMPLE" | "MCD_DB_MATCHING_REQUEST_PARAMETER" => {
            parse_parameter(project, layers, dop, &mut out)?;
        }
        "DB_DOP_SIMPLE_BASE" => {
            parse_dop_simple_base(project, dop, &mut out)?;
        }
        "MCD_DB_PARAMETER_STRUCTURE" => {
            out.insert("type".into(), "STRUCTURE".into());
            out.insert("long_name".into(), to_json(req(dop, "long_name")?));
            out.insert("description".into(), to_json(req(dop, "description")?));
            let byte_size = req_int(dop, "byte_size")?;
            out.insert(
                "byte_size".into(),
                if byte_size != 0 {
                    J::from(byte_size)
                } else {
                    J::Null
                },
            );
            let mut params = Vec::new();
            for p in req(dop, "parameters")?.as_list().unwrap_or(&[]) {
                params.push(parse_dop(project, layers, p)?);
            }
            out.insert("parameters".into(), J::Array(params));
        }
        "MCD_DB_PARAMETER_STATIC_FIELD" => {
            out.insert("type".into(), "STATIC-FIELD".into());
            out.insert(
                "fixed_number_of_items".into(),
                to_json(req(dop, "fixed_number_of_items")?),
            );
            out.insert(
                "item_byte_size".into(),
                to_json(req(dop, "item_byte_size")?),
            );
            out.insert(
                "structure".into(),
                parse_field_structure(project, layers, dop)?,
            );
        }
        "MCD_DB_PARAMETER_DYNAMIC_LENGTH_FIELD" => {
            out.insert("type".into(), "DYNAMIC-LENGTH-FIELD".into());
            let determine_dop =
                project.load_object_by_reference(req(dop, "determine_number_of_items_dop_ref")?)?;
            let mut determine = parse_dop(project, layers, &determine_dop)?;
            if determine.get("physical_base_data_type").and_then(J::as_str) != Some("A_UINT32") {
                return Err(perr("invalid data type for DETERMINE-NUMBER-OF-ITEMS DOP"));
            }
            if let J::Object(m) = &mut determine {
                m.insert(
                    "byte_position".into(),
                    to_json(req(dop, "determine_number_of_items_byte_position")?),
                );
                m.insert(
                    "bit_position".into(),
                    to_json(req(dop, "determine_number_of_items_bit_position")?),
                );
            }
            out.insert("determine_number_of_items".into(), determine);
            out.insert("offset".into(), to_json(req(dop, "first_item_offset")?));
            out.insert(
                "structure".into(),
                parse_field_structure(project, layers, dop)?,
            );
        }
        "MCD_DB_PARAMETER_DYNAMIC_ENDMARKER_FIELD" => {
            out.insert("type".into(), "DYNAMIC-ENDMARKER-FIELD".into());
            let determine_dop = project.load_object_by_reference(req(dop, "dop_base_ref")?)?;
            out.insert(
                "determine_termination_parameter".into(),
                parse_dop(project, layers, &determine_dop)?,
            );
            out.insert(
                "termination_value".into(),
                to_json(req(dop, "termination_value")?),
            );
            out.insert(
                "structure".into(),
                parse_field_structure(project, layers, dop)?,
            );
        }
        "MCD_DB_PARAMETER_END_OF_PDU_FIELD" => {
            out.insert("type".into(), "END-OF-PDU-FIELD".into());
            out.insert(
                "structure".into(),
                parse_field_structure(project, layers, dop)?,
            );
        }
        "MCD_DB_PARAMETER_MULTIPLEXER" => {
            parse_multiplexer(project, layers, dop, &mut out)?;
        }
        "DB_DOP_DTC" => {
            parse_dtc(project, dop, &mut out)?;
        }
        "MCD_DB_PARAMETER_TABLE_KEY" => {
            parse_table_key(project, layers, dop, &mut out)?;
        }
        "MCD_DB_PARAMETER_TABLESTRUCT" => {
            parse_table_struct(project, layers, dop, &mut out)?;
        }
        other => return Err(perr(format!("unknown DOP type: {other}"))),
    }

    Ok(J::Object(out))
}

/// Load and parse a FIELD's referenced BASIC-STRUCTURE.
fn parse_field_structure(project: &Project, layers: &[Value], dop: &Value) -> Result<J> {
    let struct_dop = project.load_object_by_reference(req(dop, "structure_ref")?)?;
    if req_str(&struct_dop, "#OBJECT_TYPE")? != "MCD_DB_PARAMETER_STRUCTURE" {
        return Err(perr("field structure_ref is not a BASIC-STRUCTURE"));
    }
    parse_dop(project, layers, &struct_dop)
}

fn parse_parameter(project: &Project, layers: &[Value], dop: &Value, out: &mut JMap) -> Result<()> {
    out.insert("type".into(), "PARAMETER".into());
    out.insert("long_name".into(), to_json(req(dop, "long_name")?));
    out.insert("long_name_id".into(), to_json(req(dop, "long_name_id")?));
    out.insert("description".into(), to_json(req(dop, "description")?));
    // `short_name` is the MCD identity name (`Param_…`). The PARAM-LENGTH-
    // INFO-TYPE DOP's `length_key_short_name` references the paired
    // LENGTH-KEY parameter by this name, so the encoder needs it on every
    // parameter to find the match.
    out.insert("short_name".into(), to_json(req(dop, "short_name")?));

    let byte_pos = if req(dop, "is_byte_pos_available")?.as_bool() == Some(true) {
        to_json(req(dop, "byte_position")?)
    } else {
        J::Null
    };
    out.insert("byte_position".into(), byte_pos);
    let bit_position = req_int(dop, "bit_position")?;
    out.insert("bit_position".into(), J::from(bit_position));
    if !(0..8).contains(&bit_position) {
        return Err(perr(format!(
            "BIT-POSITION {bit_position} not between 0 and 7"
        )));
    }

    let param_type = req_str(dop, "mcd_parameter_type")?;
    let default_mcd = req(dop, "default_mcd_value")?;
    let db_object_ref = req(dop, "db_object_ref")?;

    match param_type {
        "eVALUE" => {
            out.insert("parameter_type".into(), "VALUE".into());
            out.insert("default_value".into(), J::Null);
            if !default_mcd.is_null() {
                let dt = req_str(default_mcd, "data_type")?;
                if !dt.starts_with("eA_") {
                    return Err(perr(format!("strange PHYSICAL-DEFAULT-VALUE type: {dt}")));
                }
                out.insert("default_value".into(), mcd_typed_value(default_mcd)?);
            }
            let dop_field = match project.load_dop_without_pool_id(layers, db_object_ref) {
                Ok(parameter_dop) => parse_dop(project, layers, &parameter_dop)?,
                Err(_) => {
                    let object_id = field(db_object_ref, "object_id")
                        .map(to_json)
                        .unwrap_or(J::Null);
                    json!({ "#error": format!(
                        "Access to database element failed - DOP with name: {}",
                        object_id.as_str().unwrap_or("")) })
                }
            };
            out.insert("dop".into(), dop_field);
        }
        "eRESERVED" => {
            out.insert("parameter_type".into(), "RESERVED".into());
            if default_mcd.is_null() {
                return Err(perr("RESERVED has no default"));
            }
            let dt = req_str(default_mcd, "data_type")?;
            if !dt.starts_with("eA_") {
                return Err(perr(format!("strange DEFAULT-VALUE type: {dt}")));
            }
            out.insert("default_value".into(), mcd_typed_value(default_mcd)?);
            if !db_object_ref.is_null() {
                return Err(perr("RESERVED references DOP"));
            }
            out.insert(
                "dop".into(),
                parse_dop(project, layers, &reinterpret(dop, true))?,
            );
        }
        "eCODED_CONST" => {
            out.insert("parameter_type".into(), "CODED-CONST".into());
            if default_mcd.is_null() {
                return Err(perr("CODED-CONST has no default"));
            }
            let dt = req_str(default_mcd, "data_type")?;
            if !dt.starts_with("eA_") {
                return Err(perr(format!("strange CODED-DEFAULT-VALUE type: {dt}")));
            }
            out.insert("constant".into(), mcd_typed_value(default_mcd)?);
            if !db_object_ref.is_null() {
                return Err(perr("CODED-CONST references DOP"));
            }
            out.insert(
                "dop".into(),
                parse_dop(project, layers, &reinterpret(dop, false))?,
            );
        }
        "ePHYS_CONST" => {
            out.insert("parameter_type".into(), "PHYS-CONST".into());
            if default_mcd.is_null() {
                return Err(perr("PHYS-CONST has no default"));
            }
            let dt = req_str(default_mcd, "data_type")?;
            if !dt.starts_with("eA_") {
                return Err(perr(format!("strange PHYSICAL-DEFAULT-VALUE type: {dt}")));
            }
            out.insert("constant".into(), mcd_typed_value(default_mcd)?);
            let parameter_dop = project.load_dop_without_pool_id(layers, db_object_ref)?;
            out.insert("dop".into(), parse_dop(project, layers, &parameter_dop)?);
        }
        "eSYSTEM" => {
            out.insert("parameter_type".into(), "SYSTEM".into());
            out.insert("sysparam".into(), to_json(req(dop, "sys_param")?));
            out.insert("default_value".into(), J::Null);
            if !default_mcd.is_null() {
                return Err(perr("SYSTEM parameter has default"));
            }
            let parameter_dop = project.load_dop_without_pool_id(layers, db_object_ref)?;
            out.insert("dop".into(), parse_dop(project, layers, &parameter_dop)?);
        }
        // LENGTH-KEY (MCD-2D V2.2 §7.3.5.3): holds the encoded length of a
        // sibling variable-length parameter (paired by `length_key_short_name`).
        // Captured for completeness; the runtime encoder rejects structures
        // containing one rather than auto-filling the length.
        "eLENGTH_KEY" => {
            out.insert("parameter_type".into(), "LENGTH-KEY".into());
            out.insert("default_value".into(), J::Null);
            out.insert(
                "dop".into(),
                load_referenced_dop_or_error(project, layers, db_object_ref),
            );
        }
        // DYNAMIC (MCD-2D V2.2 §7.3.5.5): free-form, layout externally defined.
        // Every observed instance is an unfinished placeholder contributing zero
        // bytes. Captured so the containing routine still appears in the GUI;
        // the encoder rejects structures containing one.
        "eDYNAMIC" => {
            out.insert("parameter_type".into(), "DYNAMIC".into());
            out.insert("default_value".into(), J::Null);
            out.insert(
                "dop".into(),
                load_referenced_dop_or_error(project, layers, db_object_ref),
            );
        }
        // MATCHING-REQUEST-PARAM (MCD-2D V2.2 §7.3.5.4): response only — the
        // ECU echoes `byte_length` bytes from `request_byte_position`. No DOP.
        "eMATCHING_REQUEST_PARAM" => {
            out.insert("parameter_type".into(), "MATCHING-REQUEST-PARAM".into());
            out.insert(
                "request_byte_position".into(),
                to_json(req(dop, "request_byte_position")?),
            );
            out.insert("byte_length".into(), to_json(req(dop, "byte_length")?));
            out.insert("dop".into(), J::Null);
        }
        other => return Err(perr(format!("unknown MCD type: {other}"))),
    }
    Ok(())
}

/// Resolve a `db_object_ref` to a parsed DOP, swallowing both lookup failures
/// and downstream parse errors as `{ "#error": ... }`. Used by LENGTH-KEY /
/// DYNAMIC parameters, where the referenced DOP is informational only — the
/// runtime encoder rejects the containing structure anyway, so a deep parse
/// failure must not bring down the rest of the routine.
fn load_referenced_dop_or_error(project: &Project, layers: &[Value], db_object_ref: &Value) -> J {
    if db_object_ref.is_null() {
        return J::Null;
    }
    let object_id = || {
        field(db_object_ref, "object_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    match project.load_dop_without_pool_id(layers, db_object_ref) {
        Ok(parameter_dop) => match parse_dop(project, layers, &parameter_dop) {
            Ok(j) => j,
            Err(e) => json!({ "#error": format!("DOP '{}' parse failed: {e}", object_id()) }),
        },
        Err(_) => json!({ "#error": format!(
            "Access to database element failed - DOP with name: {}", object_id()) }),
    }
}

/// Clone a parameter object as a `DB_DOP_SIMPLE_BASE` (the RESERVED /
/// CODED-CONST "pretend it's a DOP" trick); `reserved` adds the marker that
/// permits the `A_BITFIELD` coded type.
fn reinterpret(dop: &Value, reserved: bool) -> Value {
    let mut obj = dop.as_obj().cloned().unwrap_or_default();
    obj.set("#OBJECT_TYPE", "DB_DOP_SIMPLE_BASE");
    if reserved {
        obj.set("is_reserved", true);
    }
    Value::Obj(obj)
}

fn parse_dop_simple_base(project: &Project, dop: &Value, out: &mut JMap) -> Result<()> {
    out.insert("type".into(), "DOP".into());

    let dct = req(dop, "diag_coded_type")?;
    if req(dct, "is_condensed")?.as_bool() == Some(true) {
        return Err(perr("parameter is CONDENSED"));
    }
    let coded_mcd = req_str(dct, "base_data_type_as_mcd_data_type")?;
    if !coded_mcd.starts_with("eA_") {
        return Err(perr(format!("strange BASE-DATA-TYPE: {coded_mcd}")));
    }
    let coded = strip_e(coded_mcd).to_string();
    out.insert("coded_base_data_type".into(), J::from(coded.as_str()));
    if coded == "A_BITFIELD" && !has(dop, "is_reserved") {
        return Err(perr("encountered A_BITFIELD as coded type"));
    }

    let dct_type = req_str(dct, "type")?;
    let mut bit_length: Option<i64> = None;
    let mut bit_mask: Option<Vec<u8>> = None;
    match dct_type {
        "eLEADING_LENGTH_INFO_TYPE" => {
            out.insert("diag_coded_type".into(), "LEADING-LENGTH-INFO-TYPE".into());
            let bl = req_int(dct, "bit_length")?;
            bit_length = Some(bl);
            out.insert("bit_length".into(), J::from(bl));
            if bl <= 0 {
                return Err(perr(format!("invalid BIT-LENGTH: {bl}")));
            }
        }
        "eMIN_MAX_LENGTH_TYPE" => {
            out.insert("diag_coded_type".into(), "MIN-MAX-LENGTH-TYPE".into());
            let min_length = req_int(dct, "min_length")?;
            let max_length = req_int(dct, "max_length")?;
            out.insert("min_length".into(), J::from(min_length));
            out.insert("max_length".into(), J::from(max_length));
            let termination = match req_str(dct, "termination")? {
                "eZERO" => "ZERO",
                "eHEX_FF" => "HEX-FF",
                "eENDOFPDU" => "END-OF-PDU",
                t => return Err(perr(format!("unknown TERMINATION: {t}"))),
            };
            out.insert("termination".into(), termination.into());
            if coded == "A_UNICODE2STRING" && (min_length % 2 != 0 || max_length % 2 != 0) {
                return Err(perr("MIN/MAX-LENGTH for A_UNICODE2STRING should be even"));
            }
        }
        "eSTANDARD_LENGTH_TYPE" => {
            out.insert("diag_coded_type".into(), "STANDARD-LENGTH-TYPE".into());
            let bl = req_int(dct, "bit_length")?;
            bit_length = Some(bl);
            out.insert("bit_length".into(), J::from(bl));
            if bl <= 0 {
                return Err(perr(format!("invalid BIT-LENGTH: {bl}")));
            }
            let mask = req(dct, "bit_mask")?.as_bytes().unwrap_or(&[]);
            if mask.is_empty() {
                out.insert("bit_mask".into(), J::Null);
            } else {
                bit_mask = Some(mask.to_vec());
                out.insert("bit_mask".into(), J::String(bytes_hex(mask)));
            }
        }
        // PARAM-LENGTH-INFO-TYPE (MCD-2D §7.3.6.1): the parameter's bit
        // length is supplied at runtime by a sibling LENGTH-KEY parameter
        // (carried as the embedded `length_key_parameter`). The DCT itself
        // stores a placeholder `bit_length: 0`. We record the length-key
        // reference for inspection but the encoder treats such structures
        // as unsupported (their containing LENGTH-KEY / DYNAMIC-LENGTH-FIELD
        // parameter is already rejected).
        "ePARAM_LENGTH_INFO_TYPE" => {
            out.insert("diag_coded_type".into(), "PARAM-LENGTH-INFO-TYPE".into());
            out.insert("bit_length".into(), J::Null);
            out.insert("bit_mask".into(), J::Null);
            let length_key_name = field(dct, "length_key_parameter")
                .and_then(|p| field(p, "short_name"))
                .map(to_json)
                .unwrap_or(J::Null);
            out.insert("length_key_short_name".into(), length_key_name);
        }
        t => return Err(perr(format!("unknown DIAG-CODED-TYPE type: {t}"))),
    }

    if dct_type == "eMIN_MAX_LENGTH_TYPE" {
        if !matches!(
            coded.as_str(),
            "A_BYTEFIELD" | "A_ASCIISTRING" | "A_UNICODE2STRING" | "A_UTF8STRING"
        ) {
            return Err(perr(format!("MIN-MAX-LENGTH-TYPE not allowed for {coded}")));
        }
    } else if dct_type == "ePARAM_LENGTH_INFO_TYPE" {
        // Bit length is determined at runtime by the referenced LENGTH-KEY
        // parameter; no fixed-length validation applies here.
    } else {
        let bl = bit_length.unwrap();
        if coded == "A_FLOAT32" && bl != 32 {
            return Err(perr("BIT-LENGTH for A_FLOAT32 must be 32"));
        }
        if coded == "A_FLOAT64" && bl != 64 {
            return Err(perr("BIT-LENGTH for A_FLOAT64 must be 64"));
        }
        // ODX requires a whole number of characters here, but VW ships leaves
        // that do not comply — `DOP_ASCLL105BI` (105 bits) on the OCU, whose
        // very name says the length is deliberate. Rejecting it would drop the
        // ECU variant's entire section, so record the violation and keep going;
        // the consumer reads `bit_length / 8` bytes and ignores the remainder.
        if matches!(coded.as_str(), "A_ASCIISTRING" | "A_UTF8STRING") && bl % 8 != 0 {
            out.insert(
                "#error".into(),
                J::String(format!(
                    "BIT-LENGTH for {coded} must be a multiple of 8, not {bl}"
                )),
            );
        }
        if coded == "A_UNICODE2STRING" && bl % 16 != 0 {
            return Err(perr(
                "BIT-LENGTH for A_UNICODE2STRING must be a multiple of 16",
            ));
        }
        if matches!(coded.as_str(), "A_UINT32" | "A_INT32") && !(1..=32).contains(&bl) {
            out.insert(
                "#error".into(),
                J::String(format!(
                    "BIT-LENGTH for {coded} must be between 1 and 32, not {bl}"
                )),
            );
        }
    }

    let mut encoding = strip_e(req_str(dct, "encoding")?).replace('_', "-");
    if bit_mask.is_some() && !matches!(coded.as_str(), "A_UINT32" | "A_INT32" | "A_BYTEFIELD") {
        return Err(perr(format!("type {coded} has BIT-MASK")));
    }
    // A stricter reading would reject any non-`BCD-UP` `A_BYTEFIELD` whose
    // BIT-MASK is not all-ones — a conservative check that aborts the entire
    // project dump. A non-trivial mask is harmless (the consumer applies it),
    // so it is accepted here; the actual mask was already recorded above.
    if encoding == "NONE" && matches!(coded.as_str(), "A_FLOAT32" | "A_FLOAT64") {
        encoding = "IEEE754".to_string();
    }
    let encoding_ok = matches!(
        (encoding.as_str(), coded.as_str()),
        ("BCD-UP", "A_UINT32" | "A_BYTEFIELD")
            | ("BCD-P", "A_UINT32" | "A_BYTEFIELD")
            | ("2C", "A_INT32")
            | ("1C", "A_INT32")
            | ("SM", "A_INT32")
            | ("IEEE754", "A_FLOAT32" | "A_FLOAT64")
            | ("ISO-8859-1", "A_ASCIISTRING")
            | ("ISO-8859-2", "A_ASCIISTRING")
            | ("UCS-2", "A_UNICODE2STRING")
            | ("UTF-8", "A_UTF8STRING")
            | ("NONE", "A_UINT32" | "A_BYTEFIELD" | "A_BITFIELD")
    );
    if !encoding_ok {
        return Err(perr(format!("invalid ENCODING for {coded}: {encoding}")));
    }
    out.insert("encoding".into(), J::String(encoding.clone()));
    out.insert(
        "endianness".into(),
        if req(dct, "is_high_low_byte_order")?.as_bool() == Some(true) {
            "big".into()
        } else {
            "little".into()
        },
    );

    // PHYSICAL-TYPE
    let mut physical: Option<String> = None;
    if has(dop, "physical_type") {
        let pt = req(dop, "physical_type")?;
        let phys_mcd = req_str(pt, "base_data_type_as_mcd_data_type")?;
        if !phys_mcd.starts_with("eA_") {
            return Err(perr(format!(
                "strange PHYSICAL-TYPE BASE-DATA-TYPE: {phys_mcd}"
            )));
        }
        let phys = strip_e(phys_mcd).to_string();
        out.insert("physical_base_data_type".into(), J::from(phys.as_str()));
        if phys == "A_BITFIELD" {
            return Err(perr("encountered A_BITFIELD as physical type"));
        }
        let radix = req_int(pt, "display_radix")?;
        if !matches!(radix, 2 | 8 | 10 | 16) {
            return Err(perr(format!("invalid DISPLAY-RADIX: {radix}")));
        }
        out.insert(
            "display_radix".into(),
            if phys == "A_UINT32" {
                J::from(radix)
            } else {
                J::Null
            },
        );
        let precision = if req(pt, "is_precision_available")?.as_bool() == Some(true) {
            Some(req_int(pt, "precision")?)
        } else {
            None
        };
        if precision.is_some() && !matches!(phys.as_str(), "A_FLOAT32" | "A_FLOAT64") {
            return Err(perr(format!(
                "PRECISION available for non-FLOAT type {phys}"
            )));
        }
        out.insert(
            "precision".into(),
            precision.map(J::from).unwrap_or(J::Null),
        );
        physical = Some(phys);
    }

    // UNIT
    if has(dop, "units_ref") {
        let units_ref = req(dop, "units_ref")?;
        if units_ref.is_null() {
            out.insert("units".into(), J::Null);
        } else {
            let unit = project.load_object_by_reference(units_ref)?;
            let mut u = JMap::new();
            for k in ["long_name", "long_name_id", "description", "display_name"] {
                u.insert(k.into(), to_json(req(&unit, k)?));
            }
            u.insert(
                "factor_si_to_unit".into(),
                to_json(req(&unit, "factor_si_to_unit")?),
            );
            u.insert(
                "offset_si_to_unit".into(),
                to_json(req(&unit, "offset_si_to_unit")?),
            );
            let pd = req(&unit, "physical_dimension")?;
            if pd.is_null() {
                u.insert("si_unit".into(), J::Null);
            } else {
                let mut si = JMap::new();
                for k in [
                    "length_exponent",
                    "mass_exponent",
                    "time_exponent",
                    "current_exponent",
                    "temperature_exponent",
                    "molar_amount_exponent",
                    "luminous_intensity_exponent",
                ] {
                    si.insert(k.into(), to_json(req(pd, k)?));
                }
                u.insert("si_unit".into(), J::Object(si));
            }
            out.insert("units".into(), J::Object(u));
        }
    }

    // INTERNAL-CONSTR
    if has(dop, "internal_constraint_ref") {
        let ic_ref = req(dop, "internal_constraint_ref")?;
        if ic_ref.is_null() {
            out.insert("internal_constraint".into(), J::Null);
        } else {
            let ic = project.load_object_by_reference(ic_ref)?;
            if req(&ic, "is_computed")?.as_bool() == Some(true) {
                return Err(perr("IC should not be computed"));
            }
            out.insert(
                "internal_constraint".into(),
                interval_constraint(&ic, &coded, false)?,
            );
        }
    }

    // PHYS-CONSTR
    if has(dop, "physical_constraint_ref") {
        let pc_ref = req(dop, "physical_constraint_ref")?;
        if pc_ref.is_null() {
            out.insert("physical_constraint".into(), J::Null);
        } else {
            let phys = physical
                .as_deref()
                .ok_or_else(|| perr("PC without physical type"))?;
            if !matches!(
                phys,
                "A_INT32" | "A_UINT32" | "A_FLOAT32" | "A_FLOAT64" | "A_BYTEFIELD"
            ) {
                return Err(perr(format!(
                    "PC only allowed for numerical physical types, not {phys}"
                )));
            }
            let pc = project.load_object_by_reference(pc_ref)?;
            if req(&pc, "is_computed")?.as_bool() != Some(true) {
                return Err(perr("PC should be computed"));
            }
            out.insert(
                "physical_constraint".into(),
                interval_constraint(&pc, phys, true)?,
            );
        }
    }

    // COMPU-METHOD
    if has(dop, "compu_method") {
        parse_compu_method(req(dop, "compu_method")?, &coded, physical.as_deref(), out)?;
    }
    Ok(())
}

/// Build an `internal_constraint` / `physical_constraint` JSON object from an
/// `MCD_CONSTRAINT`. `physical` selects the PC limit handling (the limits may
/// be absent) versus the IC handling (limits present, data type checked).
fn interval_constraint(constraint: &Value, expected: &str, physical: bool) -> Result<J> {
    let interval = req(constraint, "interval")?;
    let mut m = JMap::new();
    m.insert(
        "lower_limit".into(),
        interval_limit(interval, "lower", expected, physical)?,
    );
    m.insert(
        "upper_limit".into(),
        interval_limit(interval, "upper", expected, physical)?,
    );
    let mut scales = Vec::new();
    let scale_constraints = req(constraint, "scale_constraints")?;
    if !physical && scale_constraints.is_null() {
        return Err(perr("IC has no SCALE-CONSTRS"));
    }
    for sc in scale_constraints.as_list().unwrap_or(&[]) {
        let sc_interval = req(sc, "interval")?;
        let mut s = JMap::new();
        s.insert(
            "lower_limit".into(),
            interval_limit(sc_interval, "lower", expected, physical)?,
        );
        s.insert(
            "upper_limit".into(),
            interval_limit(sc_interval, "upper", expected, physical)?,
        );
        let range_info = req_str(sc, "range_info")?;
        s.insert(
            "validity".into(),
            J::String(range_info.get(7..).unwrap_or("").replace('_', "-")),
        );
        s.insert("short_label".into(), to_json(req(sc, "short_label")?));
        s.insert("description".into(), to_json(req(sc, "description")?));
        scales.push(J::Object(s));
    }
    m.insert("scale_constraints".into(), J::Array(scales));
    Ok(J::Object(m))
}

/// One `{type, value}` limit from an `MCD_INTERVAL` (`which` = "lower"/"upper").
fn interval_limit(interval: &Value, which: &str, expected: &str, physical: bool) -> Result<J> {
    let limit_value = req(interval, &format!("{which}_limit"))?;
    let limit_type = req_str(interval, &format!("{which}_limit_type"))?;
    if physical && limit_value.is_null() {
        return Ok(json!({ "type": "INFINITE", "value": J::Null }));
    }
    let ty = strip_limit(limit_type);
    if ty == "INFINITE" {
        return Ok(json!({ "type": "INFINITE", "value": J::Null }));
    }
    let dt = req_str(limit_value, "data_type")?;
    if dt != format!("e{expected}") {
        return Err(perr(format!(
            "constraint limit data type {dt} != e{expected}"
        )));
    }
    Ok(json!({ "type": ty, "value": to_json(req(limit_value, "value")?) }))
}

fn parse_compu_method(
    compu_method: &Value,
    coded: &str,
    physical: Option<&str>,
    out: &mut JMap,
) -> Result<()> {
    let category = req_str(compu_method, "compu_category")?;
    let physical = physical.ok_or_else(|| perr("COMPU-METHOD without physical type"))?;

    // calculation_type — a check for `not in ['eIDENTICAL', 'eTEXTTABLE']`
    // misses the actual enum token `eTEXTTAB` (no trailing `LE`), so the
    // calculation type is in fact computed for TEXTTABLE too. Preserved here.
    let calc = if category == "eIDENTICAL" {
        J::Null
    } else if matches!(coded, "A_FLOAT32" | "A_FLOAT64")
        || matches!(physical, "A_FLOAT32" | "A_FLOAT64")
    {
        "A_FLOAT64".into()
    } else if coded == "A_UINT32" && physical == "A_UINT32" {
        "A_UINT32".into()
    } else {
        "A_INT32".into()
    };
    out.insert("calculation_type".into(), calc);

    let i2p = field(compu_method, "compu_internal_to_phys");
    let scales = i2p
        .and_then(|v| v.as_obj())
        .and_then(|o| o.get("compu_scales"))
        .and_then(Value::as_list)
        .unwrap_or(&[]);
    let default_value = i2p.and_then(|v| field(v, "compu_default_value"));

    match category {
        "eIDENTICAL" => {
            out.insert("compu_category".into(), "IDENTICAL".into());
            if field(compu_method, "compu_internal_to_phys").is_some_and(|v| !v.is_null())
                || field(compu_method, "compu_phys_to_internal").is_some_and(|v| !v.is_null())
            {
                return Err(perr("COMPU-INTERNAL/PHYS not allowed for IDENTICAL"));
            }
        }
        "eLINEAR" => {
            out.insert("compu_category".into(), "LINEAR".into());
            if scales.len() != 1 {
                return Err(perr(format!(
                    "LINEAR needs exactly one COMPU-SCALE, has {}",
                    scales.len()
                )));
            }
            out.insert(
                "compu_scale".into(),
                linear_scale(&scales[0], coded, physical)?,
            );
            check_linear_types(coded, physical, "LINEAR")?;
        }
        "eSCALE_LINEAR" => {
            out.insert("compu_category".into(), "SCALE-LINEAR".into());
            if scales.is_empty() {
                return Err(perr("SCALE-LINEAR needs at least one COMPU-SCALE"));
            }
            let mut list = Vec::new();
            for sc in scales {
                list.push(linear_scale(sc, coded, physical)?);
            }
            out.insert("compu_scales".into(), J::Array(list));
            out.insert(
                "compu_default_value".into(),
                scale_default_value(default_value)?,
            );
            check_linear_types(coded, physical, "SCALE-LINEAR")?;
        }
        "eSCALE_RAT_FUNC" => {
            out.insert("compu_category".into(), "SCALE-RAT-FUNC".into());
            if scales.is_empty() {
                return Err(perr("SCALE-RAT-FUNC needs at least one COMPU-SCALE"));
            }
            let mut list = Vec::new();
            for sc in scales {
                let rc = req(sc, "compu_rational_coeffs")?;
                let numerator = polynomial_to_string(&coeffs(req(rc, "numerator")?));
                let denominator = polynomial_to_string(&coeffs(req(rc, "denominator")?));
                if denominator == "0" {
                    return Err(perr("denominator is 0"));
                }
                let mut m = compu_scale_limits(sc, coded, physical)?;
                m.insert(
                    "formula".into(),
                    J::String(format!("({numerator}) / ({denominator})")),
                );
                list.push(J::Object(m));
            }
            out.insert("compu_scales".into(), J::Array(list));
            out.insert(
                "compu_default_value".into(),
                scale_default_value(default_value)?,
            );
            check_linear_types(coded, physical, "SCALE-RAT-FUNC")?;
        }
        "eTEXTTAB" => {
            out.insert("compu_category".into(), "TEXTTABLE".into());
            if scales.is_empty() {
                return Err(perr("TEXTTABLE needs at least one COMPU-SCALE"));
            }
            let mut list = Vec::new();
            for sc in scales {
                let lower = req(sc, "lower_limit_as_coded_value")?;
                let upper = req(sc, "upper_limit_as_coded_value")?;
                if req_str(lower, "limit_type")? != "eLIMIT_CLOSED"
                    || req_str(upper, "limit_type")? != "eLIMIT_CLOSED"
                {
                    return Err(perr("TEXTTABLE LIMITs must be CLOSED"));
                }
                let lower_mcd = req(lower, "mcd_value")?;
                let upper_mcd = req(upper, "mcd_value")?;
                if req_str(lower_mcd, "data_type")? != format!("e{coded}")
                    || req_str(upper_mcd, "data_type")? != format!("e{coded}")
                {
                    return Err(perr("TEXTTABLE LIMIT data types do not match coded type"));
                }
                let lower_val = to_json(req(lower_mcd, "value")?);
                let upper_val = to_json(req(upper_mcd, "value")?);
                if matches!(coded, "A_ASCIISTRING" | "A_UNICODE2STRING") && lower_val != upper_val {
                    return Err(perr("TEXTTABLE string UPPER-LIMIT != LOWER-LIMIT"));
                }
                let compu_const = req(sc, "compu_const")?;
                if req_str(compu_const, "data_type")? != format!("e{physical}") {
                    return Err(perr("COMPU-CONST data type does not match physical type"));
                }
                let mut m = JMap::new();
                m.insert("lower_limit".into(), lower_val);
                m.insert("upper_limit".into(), upper_val);
                m.insert("long_name".into(), to_json(req(compu_const, "value")?));
                m.insert("long_name_id".into(), to_json(req(sc, "long_name_id")?));
                list.push(J::Object(m));
            }
            out.insert("compu_scales".into(), J::Array(list));
            let dv = match default_value {
                Some(v) if !v.is_null() => {
                    if req_str(v, "data_type")? != format!("e{physical}") {
                        return Err(perr("COMPU-DEFAULT-VALUE data type mismatch"));
                    }
                    to_json(req(v, "value")?)
                }
                _ => J::Null,
            };
            out.insert("compu_default_value".into(), dv);
            if !matches!(physical, "A_UNICODE2STRING") {
                return Err(perr(format!(
                    "physical type {physical} not allowed for TEXTTABLE"
                )));
            }
        }
        "eTAB_INTP" => {
            out.insert("compu_category".into(), "TAB-INTP".into());
            if scales.len() < 2 {
                return Err(perr("TAB-INTP needs at least 2 COMPU-SCALEs"));
            }
            let mut list = Vec::new();
            for sc in scales {
                let lower = req(sc, "lower_limit_as_coded_value")?;
                let lower_mcd = req(lower, "mcd_value")?;
                if req_str(lower_mcd, "data_type")? != format!("e{coded}") {
                    return Err(perr("TAB-INTP LOWER-LIMIT data type mismatch"));
                }
                if req_str(lower, "limit_type")? != "eLIMIT_CLOSED" {
                    return Err(perr("TAB-INTP LOWER-LIMIT must be CLOSED"));
                }
                let compu_const = req(sc, "compu_const")?;
                if req_str(compu_const, "data_type")? != "eA_UNICODE2STRING" {
                    return Err(perr("TAB-INTP COMPU-CONST is not a string"));
                }
                let mut m = JMap::new();
                m.insert("limit".into(), to_json(req(lower_mcd, "value")?));
                m.insert("compu_const".into(), to_json(req(compu_const, "value")?));
                list.push(J::Object(m));
            }
            out.insert("compu_scales".into(), J::Array(list));
            check_linear_types(coded, physical, "TAB-INTP")?;
        }
        other => return Err(perr(format!("unknown compu_category: {other}"))),
    }
    Ok(())
}

fn check_linear_types(coded: &str, physical: &str, ctx: &str) -> Result<()> {
    let ok = ["A_INT32", "A_UINT32", "A_FLOAT32", "A_FLOAT64"];
    if !ok.contains(&coded) {
        return Err(perr(format!("coded type {coded} not allowed for {ctx}")));
    }
    if !ok.contains(&physical) {
        return Err(perr(format!(
            "physical type {physical} not allowed for {ctx}"
        )));
    }
    Ok(())
}

/// A LINEAR / SCALE-LINEAR COMPU-SCALE: the four limits plus the affine formula.
fn linear_scale(scale: &Value, coded: &str, physical: &str) -> Result<J> {
    let rc = req(scale, "compu_rational_coeffs")?;
    let numerator = coeffs(req(rc, "numerator")?);
    let denominator = coeffs(req(rc, "denominator")?);
    let (offset, factor, divisor) = linear_terms(&numerator, &denominator)?;
    let mut m = compu_scale_limits(scale, coded, physical)?;
    m.insert(
        "formula".into(),
        J::String(format!("({offset} + (x * {factor})) / {divisor}")),
    );
    Ok(J::Object(m))
}

/// A SCALE-* `compu_default_value` — its inner value, which must be a string.
fn scale_default_value(default_value: Option<&Value>) -> Result<J> {
    match default_value {
        Some(v) if !v.is_null() => {
            if req_str(v, "data_type")? != "eA_UNICODE2STRING" {
                return Err(perr("COMPU-DEFAULT-VALUE is not A_UNICODE2STRING"));
            }
            Ok(to_json(req(v, "value")?))
        }
        _ => Ok(J::Null),
    }
}

fn parse_multiplexer(
    project: &Project,
    layers: &[Value],
    dop: &Value,
    out: &mut JMap,
) -> Result<()> {
    out.insert("type".into(), "MUX".into());
    out.insert("byte_position".into(), to_json(req(dop, "byte_position")?));

    let switch_key = req(dop, "switch_key")?;
    let switch_dop = project.load_object_by_reference(req(switch_key, "dop_base_ref")?)?;
    let mut switch = parse_dop(project, layers, &switch_dop)?;
    if let J::Object(m) = &mut switch {
        m.insert(
            "byte_position".into(),
            to_json(req(switch_key, "byte_position")?),
        );
        if m.get("diag_coded_type").and_then(J::as_str) != Some("STANDARD-LENGTH-TYPE") {
            return Err(perr("SWITCH-KEY DOP must be STANDARD-LENGTH-TYPE"));
        }
        let bit = req_int(switch_key, "bit_position")?;
        if !(0..8).contains(&bit) {
            return Err(perr(format!(
                "SWITCH-KEY BIT-POSITION {bit} not between 0 and 7"
            )));
        }
        m.insert("bit_position".into(), J::from(bit));
    }
    out.insert("switch_key".into(), switch);

    let mut cases = Vec::new();
    for case in req(dop, "cases")?.as_list().unwrap_or(&[]) {
        let mut c = JMap::new();
        c.insert("long_name".into(), to_json(req(case, "long_name")?));
        c.insert("description".into(), to_json(req(case, "description")?));
        let lower = req(case, "lower_limit")?;
        let upper = req(case, "upper_limit")?;
        if req_str(lower, "limit_type")? != "eLIMIT_CLOSED"
            || req_str(upper, "limit_type")? != "eLIMIT_CLOSED"
        {
            return Err(perr("SWITCH-CASE limits must be CLOSED"));
        }
        let lower_mcd = req(lower, "mcd_value")?;
        let upper_mcd = req(upper, "mcd_value")?;
        if req_str(lower_mcd, "data_type")? != "eA_UNICODE2STRING"
            || req_str(upper_mcd, "data_type")? != "eA_UNICODE2STRING"
        {
            return Err(perr("SWITCH-CASE limits are not strings"));
        }
        c.insert("lower_limit".into(), to_json(req(lower_mcd, "value")?));
        c.insert("upper_limit".into(), to_json(req(upper_mcd, "value")?));
        let struct_dop = project.load_object_by_reference(req(case, "structure_dop_ref")?)?;
        if req_str(&struct_dop, "#OBJECT_TYPE")? != "MCD_DB_PARAMETER_STRUCTURE" {
            return Err(perr("SWITCH-CASE structure is not a BASIC-STRUCTURE"));
        }
        c.insert("structure".into(), parse_dop(project, layers, &struct_dop)?);
        cases.push(J::Object(c));
    }
    out.insert("cases".into(), J::Array(cases));

    let default_case = req(dop, "default_case")?;
    let dc = if !default_case.is_null()
        && field(default_case, "structure_dop_ref").is_some_and(|v| !v.is_null())
    {
        let mut d = JMap::new();
        d.insert("long_name".into(), to_json(req(default_case, "long_name")?));
        if !req(default_case, "description")?.is_null() {
            return Err(perr("DEFAULT-CASE has DESCRIPTION"));
        }
        let struct_dop =
            project.load_object_by_reference(req(default_case, "structure_dop_ref")?)?;
        if req_str(&struct_dop, "#OBJECT_TYPE")? != "MCD_DB_PARAMETER_STRUCTURE" {
            return Err(perr("DEFAULT-CASE structure is not a BASIC-STRUCTURE"));
        }
        d.insert("structure".into(), parse_dop(project, layers, &struct_dop)?);
        J::Object(d)
    } else {
        J::Null
    };
    out.insert("default_case".into(), dc);
    Ok(())
}

fn parse_dtc(project: &Project, dop: &Value, out: &mut JMap) -> Result<()> {
    out.insert("type".into(), "DTC".into());
    let dct = req(dop, "diag_coded_type")?;
    let pt = req(dop, "physical_type")?;
    let cm = req(dop, "compu_method")?;
    if req_str(dct, "type")? != "eSTANDARD_LENGTH_TYPE" {
        return Err(perr("DTC DIAG-CODED-TYPE must be STANDARD-LENGTH-TYPE"));
    }
    if req_int(dct, "bit_length")? != 24 {
        return Err(perr("DTC BIT-LENGTH must be 24"));
    }
    if !req(dct, "bit_mask")?.as_bytes().unwrap_or(&[]).is_empty() {
        return Err(perr("DTC must have no BIT-MASK"));
    }
    if req_str(dct, "encoding")? != "eNONE" {
        return Err(perr("DTC ENCODING must be NONE"));
    }
    if req(dct, "is_high_low_byte_order")?.as_bool() != Some(true) {
        return Err(perr("DTC IS-HIGH-LOW-BYTE-ORDER must be true"));
    }
    if req_str(dct, "base_data_type_as_mcd_data_type")? != "eA_UINT32" {
        return Err(perr("DTC coded BASE-DATA-TYPE must be A_UINT32"));
    }
    if req_str(pt, "base_data_type_as_mcd_data_type")? != "eA_UINT32" {
        return Err(perr("DTC physical BASE-DATA-TYPE must be A_UINT32"));
    }
    if req_str(cm, "compu_category")? != "eIDENTICAL" {
        return Err(perr("DTC COMPU-METHOD CATEGORY must be IDENTICAL"));
    }
    out.insert("short_name".into(), to_json(req(dop, "short_name")?));
    out.insert("long_name".into(), to_json(req(dop, "long_name")?));
    out.insert("coded_base_data_type".into(), "A_UINT32".into());
    out.insert("diag_coded_type".into(), "STANDARD-LENGTH-TYPE".into());
    out.insert("bit_length".into(), J::from(24));
    out.insert("bit_mask".into(), J::Null);
    out.insert("encoding".into(), "NONE".into());
    out.insert("endianness".into(), "big".into());
    out.insert("physical_base_data_type".into(), "A_UINT32".into());
    out.insert("display_radix".into(), J::from(16));
    out.insert("precision".into(), J::Null);
    out.insert("units".into(), J::Null);
    out.insert("internal_constraint".into(), J::Null);
    out.insert("physical_constraint".into(), J::Null);
    out.insert("compu_category".into(), "IDENTICAL".into());

    let mut dtcs = Vec::new();
    for entry in req(dop, "diag_trouble_codes_ref_map")?
        .as_list()
        .unwrap_or(&[])
    {
        let dtc = project.load_object_by_reference(req(entry, "reference")?)?;
        if req_str(&dtc, "#OBJECT_TYPE")? != "MCD_DB_DIAG_TROUBLE_CODE" {
            return Err(perr("referenced object is not a DTC"));
        }
        let trouble_code = req_int(&dtc, "trouble_code")?;
        if trouble_code != req_int(entry, "map_key")? {
            return Err(perr("DTC trouble code does not match map key"));
        }
        let mut d = JMap::new();
        d.insert("trouble_code".into(), J::from(trouble_code));
        d.insert("label".into(), to_json(req(&dtc, "label")?));
        d.insert("short_name".into(), to_json(req(&dtc, "short_name")?));
        d.insert("dtc".into(), to_json(req(&dtc, "trouble_code_text")?));
        d.insert("description".into(), to_json(req(&dtc, "description")?));
        d.insert("level".into(), to_json(req(&dtc, "level")?));
        dtcs.push(J::Object(d));
    }
    out.insert("dtc_list".into(), J::Array(dtcs));
    Ok(())
}

fn parse_table_key(project: &Project, layers: &[Value], dop: &Value, out: &mut JMap) -> Result<()> {
    out.insert("type".into(), "TABLE-KEY".into());
    out.insert("name".into(), to_json(req(dop, "short_name")?));
    out.insert("byte_position".into(), to_json(req(dop, "byte_position")?));
    out.insert("bit_position".into(), to_json(req(dop, "bit_position")?));

    let table = project.load_object_by_reference(req(dop, "table_ref")?)?;
    if req_str(&table, "#OBJECT_TYPE")? != "MCD_DB_TABLE" {
        return Err(perr("TABLE-KEY table_ref is not a TABLE"));
    }
    let table_key_dop = project.load_object_by_reference(req(&table, "dop_simple_ref")?)?;
    let parsed = parse_dop(project, layers, &table_key_dop)?;

    let get = |k: &str| parsed.get(k).and_then(J::as_str);
    if get("coded_base_data_type") != Some("A_UINT32") {
        return Err(perr("table key coded type must be A_UINT32"));
    }
    if get("physical_base_data_type") != Some("A_UNICODE2STRING") {
        return Err(perr("table key physical type must be A_UNICODE2STRING"));
    }
    if get("diag_coded_type") != Some("STANDARD-LENGTH-TYPE") {
        return Err(perr("table key must be STANDARD-LENGTH-TYPE"));
    }
    if get("encoding") != Some("NONE") {
        return Err(perr("table key encoding must be NONE"));
    }
    if get("compu_category") != Some("TEXTTABLE") {
        return Err(perr("table key must be TEXTTABLE"));
    }
    let bit_length = parsed.get("bit_length").and_then(J::as_i64);
    let bit_mask = parsed.get("bit_mask").and_then(J::as_str);
    match bit_length {
        Some(8) => {
            if bit_mask.is_some_and(|m| m != "FF") {
                return Err(perr("unexpected BIT-MASK for table key"));
            }
        }
        Some(16) => {
            if bit_mask.is_some_and(|m| m != "FFFF") {
                return Err(perr("unexpected BIT-MASK for table key"));
            }
        }
        other => return Err(perr(format!("unexpected table key BIT-LENGTH: {other:?}"))),
    }
    out.insert(
        "bit_length".into(),
        parsed.get("bit_length").cloned().unwrap_or(J::Null),
    );
    out.insert(
        "endianness".into(),
        parsed.get("endianness").cloned().unwrap_or(J::Null),
    );

    let mut keys = Vec::new();
    for scale in parsed
        .get("compu_scales")
        .and_then(J::as_array)
        .unwrap_or(&Vec::new())
    {
        let lower = scale.get("lower_limit");
        let upper = scale.get("upper_limit");
        if lower != upper {
            return Err(perr("table key LOWER- and UPPER-LIMIT must match"));
        }
        let mut k = JMap::new();
        k.insert("key_value".into(), lower.cloned().unwrap_or(J::Null));
        k.insert(
            "long_name".into(),
            scale.get("long_name").cloned().unwrap_or(J::Null),
        );
        k.insert(
            "long_name_id".into(),
            scale.get("long_name_id").cloned().unwrap_or(J::Null),
        );
        keys.push(J::Object(k));
    }
    out.insert("keys".into(), J::Array(keys));
    Ok(())
}

fn parse_table_struct(
    project: &Project,
    layers: &[Value],
    dop: &Value,
    out: &mut JMap,
) -> Result<()> {
    out.insert("type".into(), "TABLE-STRUCT".into());
    out.insert(
        "key_parameter_name".into(),
        to_json(req(dop, "key_param_short_name")?),
    );
    out.insert("byte_position".into(), to_json(req(dop, "byte_position")?));
    out.insert("bit_position".into(), to_json(req(dop, "bit_position")?));

    let table = project.load_object_by_reference(req(dop, "table_ref")?)?;
    if req_str(&table, "#OBJECT_TYPE")? != "MCD_DB_TABLE" {
        return Err(perr("TABLE-STRUCT table_ref is not a TABLE"));
    }
    let mut rows = Vec::new();
    for entry in req(&table, "table_key_map")?.as_list().unwrap_or(&[]) {
        let table_entry = project.load_object_by_reference(req(entry, "reference")?)?;
        if req_str(&table_entry, "#OBJECT_TYPE")? != "MCD_DB_TABLE_PARAMETER" {
            return Err(perr("table entry is not MCD_DB_TABLE_PARAMETER"));
        }
        let parameter = req(&table_entry, "parameter")?;
        if req_str(parameter, "#OBJECT_TYPE")? != "MCD_DB_PARAMETER" {
            return Err(perr("table entry parameter is not MCD_DB_PARAMETER"));
        }
        let row = parse_dop(project, layers, parameter)?;
        if row.get("long_name").and_then(J::as_str) != req(entry, "map_key")?.as_str() {
            return Err(perr("table row long_name does not match table key"));
        }
        rows.push(row);
    }
    out.insert("table_rows".into(), J::Array(rows));
    Ok(())
}
