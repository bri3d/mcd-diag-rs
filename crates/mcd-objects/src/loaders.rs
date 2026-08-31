//! The ~77 MCD/ODX object loaders.
//!
//! Each `fn(&mut DbStream) -> Result<Value>` parses one object body. Field
//! insertion order is significant and preserved exactly, keeping the `printer`
//! debug output stable.

use crate::common::{self, RefKind};
use crate::dispatch::{load_object_from_stream as load_object, load_object_if_exists as opt};
use crate::enums;
use crate::error::{ObjError, Result};
use crate::stream::DbStream;
use crate::value::{Object, Value};

type Loader = fn(&mut DbStream) -> Result<Value>;

/// Call `loader`, then stamp `#OBJECT_TYPE` on the resulting object — the
/// inline-embed pattern (`{'#OBJECT_TYPE': T}.update(T.load(stream))`).
fn embed(s: &mut DbStream, loader: Loader, type_name: &str) -> Result<Value> {
    let mut o = loader(s)?.into_obj();
    o.prepend("#OBJECT_TYPE", type_name);
    Ok(o.into())
}

/// Whether a value is present (i.e. not `Null`).
fn present(v: &Value) -> bool {
    !v.is_null()
}

// ─────────────────────────── structural collections ──────────────────────────

fn collection_u32(s: &mut DbStream) -> Result<Value> {
    let count = s.numeric(4, false)?;
    let mut list = Vec::new();
    for _ in 0..count {
        list.push(opt(s)?);
    }
    Ok(Value::List(list))
}

fn collection_u16(s: &mut DbStream) -> Result<Value> {
    let count = s.numeric(2, false)?;
    let mut list = Vec::new();
    for _ in 0..count {
        list.push(opt(s)?);
    }
    Ok(Value::List(list))
}

pub fn db_cases(s: &mut DbStream) -> Result<Value> {
    collection_u32(s)
}
pub fn db_compu_scales(s: &mut DbStream) -> Result<Value> {
    collection_u32(s)
}
pub fn mcd_db_code_informations(s: &mut DbStream) -> Result<Value> {
    collection_u32(s)
}
pub fn mcd_db_matching_parameters(s: &mut DbStream) -> Result<Value> {
    collection_u32(s)
}
pub fn mcd_db_matching_patterns(s: &mut DbStream) -> Result<Value> {
    collection_u32(s)
}
pub fn mcd_scale_constraints(s: &mut DbStream) -> Result<Value> {
    collection_u32(s)
}
pub fn mcd_db_parameters(s: &mut DbStream) -> Result<Value> {
    collection_u16(s)
}
pub fn mcd_db_request_parameters(s: &mut DbStream) -> Result<Value> {
    mcd_db_parameters(s)
}
pub fn mcd_db_response_parameters(s: &mut DbStream) -> Result<Value> {
    collection_u16(s)
}
pub fn mcd_db_vehicle_connectors(s: &mut DbStream) -> Result<Value> {
    collection_u16(s)
}
pub fn mcd_db_vehicle_connector_pins(s: &mut DbStream) -> Result<Value> {
    collection_u16(s)
}

// ──────────────────────────────── CASE / SWITCH ──────────────────────────────

pub fn db_case_base(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    let (s4, s5, s6) = (s.ascii_string()?, s.ascii_string()?, s.ascii_string()?);
    if s4.is_some() || s5.is_some() || s6.is_some() {
        return Err(ObjError::assert(
            "DB_CASE_BASE",
            format!("not None: {s4:?} {s5:?} {s6:?}"),
        ));
    }
    let dop_ref = if s.u8()? == 0 {
        Value::Null
    } else {
        common::load_reference(s, false, false)?
    };
    o.set("structure_dop_ref", dop_ref);
    Ok(o.into())
}

pub fn db_case(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("lower_limit", opt(s)?);
    o.set("upper_limit", opt(s)?);
    if !present(o.get("lower_limit").unwrap()) || !present(o.get("upper_limit").unwrap()) {
        return Err(ObjError::assert("DB_CASE", "need both limits"));
    }
    o.extend(db_case_base(s)?.into_obj());
    Ok(o.into())
}

pub fn db_default_case(s: &mut DbStream) -> Result<Value> {
    db_case_base(s)
}

pub fn db_switch_key(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("bit_position", s.u8()? as i64);
    o.set("byte_position", s.numeric(4, false)?);
    o.set("is_byte_pos_available", true);
    o.set("dop_base_ref", common::load_reference(s, false, false)?);
    Ok(o.into())
}

pub fn db_key_vector(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("keys", common::load_ascii_string_vector(s)?);
    Ok(o.into())
}

// ─────────────────────────────────── COMPU ───────────────────────────────────

pub fn db_compu_base(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("compu_scales", opt(s)?);
    o.set("compu_default_value", common::load_mcd_value(s)?);
    o.set("compu_code_byte_stream", common::load_mcd_value(s)?);
    o.set("code_information", opt(s)?);
    o.set("compu_inverse_value", common::load_mcd_value(s)?);
    Ok(o.into())
}

pub fn db_compu_method(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let category = enums::edb_compu_category(s.u8()? as u32)?;
    o.set("compu_category", category);
    o.set("compu_phys_to_internal", opt(s)?);
    o.set("compu_internal_to_phys", opt(s)?);
    if category == "eTEXTTAB" {
        let p2i_inv = o
            .get("compu_phys_to_internal")
            .and_then(Value::as_obj)
            .and_then(|c| c.get("compu_inverse_value"))
            .is_some_and(present);
        if p2i_inv {
            o.set("compu_inverse_val_id", s.ascii_string()?);
        }
        let i2p_def = o
            .get("compu_internal_to_phys")
            .and_then(Value::as_obj)
            .and_then(|c| c.get("compu_default_value"))
            .is_some_and(present);
        if i2p_def {
            o.set("compu_default_val_id", s.ascii_string()?);
        }
    }
    Ok(o.into())
}

pub fn db_compu_rational_coeffs(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    for key in ["numerator", "denominator"] {
        let count = s.u8()?;
        let mut list = Vec::new();
        for _ in 0..count {
            list.push(Value::Float(s.f64()?));
        }
        o.set(key, list);
    }
    Ok(o.into())
}

pub fn db_compu_scale(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("long_name_id", s.ascii_string()?);
    o.set("compu_inverse_rational_coeffs", opt(s)?);
    o.set("compu_rational_coeffs", opt(s)?);
    o.set("lower_limit", opt(s)?);
    o.set("upper_limit", opt(s)?);
    o.set("compu_const", common::load_mcd_value(s)?);
    o.set("compu_inverse_value", common::load_mcd_value(s)?);
    o.set("compu_const_as_coded_value", common::load_mcd_value(s)?);
    o.set("lower_limit_as_coded_value", opt(s)?);
    o.set("upper_limit_as_coded_value", opt(s)?);
    Ok(o.into())
}

pub fn mcd_db_code_information(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    for key in [
        "code_file",
        "encryption",
        "syntax",
        "revision",
        "entry_point",
    ] {
        o.set(key, s.unicode_string()?);
    }
    o.set(
        "library_refs",
        common::load_string_to_reference_map(s, false, false, true)?,
    );
    Ok(o.into())
}

// ─────────────────────────── LIMIT / CONSTRAINT / INTERVAL ───────────────────

pub fn db_limit(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("mcd_value", common::load_mcd_value(s)?);
    o.set(
        "limit_type",
        enums::mcd_limit_type(s.u8()? as u32 + 0x6D00)?,
    );
    Ok(o.into())
}

pub fn mcd_interval(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("lower_limit", common::load_mcd_value(s)?);
    o.set("upper_limit", common::load_mcd_value(s)?);
    let flags = s.u8()?;
    let lower = if flags & 0x02 != 0 {
        0x6D03
    } else if flags & 0x01 != 0 {
        0x6D02
    } else {
        0x6D01
    };
    let upper = if flags & 0x20 != 0 {
        0x6D03
    } else if flags & 0x10 != 0 {
        0x6D02
    } else {
        0x6D01
    };
    o.set("lower_limit_type", enums::mcd_limit_type(lower)?);
    o.set("upper_limit_type", enums::mcd_limit_type(upper)?);
    Ok(o.into())
}

pub fn mcd_constraint(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("interval", opt(s)?);
    o.set("scale_constraints", opt(s)?);
    o.set("is_computed", s.u8()? != 0);
    Ok(o.into())
}

pub fn mcd_scale_constraint(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("interval", opt(s)?);
    o.set("range_info", enums::mcd_range_info(0x600 + s.u8()? as u32)?);
    o.set("description", s.unicode_string()?);
    o.set("description_id", s.ascii_string()?);
    o.set("short_label", s.ascii_string()?);
    o.set("short_label_id", s.ascii_string()?);
    o.set("is_computed", s.u8()? != 0);
    Ok(o.into())
}

// ─────────────────────────────── TYPE DESCRIPTORS ────────────────────────────

/// `initEncoding` — validates an encoding against the base type; errors if the
/// legal encoding differs from what was stored.
fn init_encoding(base: &str, encoding: &str) -> Result<&'static str> {
    let normalized: &str = match base {
        "eDB_INT32" => {
            if matches!(encoding, "e1C" | "e2C" | "eSM") {
                encoding
            } else {
                "e2C"
            }
        }
        "eDB_UINT32" | "eDB_BYTEFIELD" => {
            if matches!(encoding, "eBCD_P" | "eBCD_UP") {
                encoding
            } else {
                "eNONE"
            }
        }
        "eDB_FLOAT32" | "eDB_FLOAT64" => {
            if encoding == "eIEEE754" {
                encoding
            } else {
                "eNONE"
            }
        }
        "eDB_ASCIISTRING" => {
            if matches!(encoding, "eISO_8859_1" | "eISO_8859_2" | "eWINDOWS_1252") {
                encoding
            } else {
                "eISO_8859_1"
            }
        }
        "eDB_UTF8STRING" => "eUTF_8",
        "eDB_UNICODE2STRING" => "eUCS_2",
        "eDB_BITFIELD" => "eNONE",
        _ => "eNONE",
    };
    if normalized != encoding {
        return Err(ObjError::assert(
            "DB_DIAG_CODED_TYPE",
            format!("encoding changed from {encoding} to {normalized} for type {base}"),
        ));
    }
    // Return the matching `'static` token so the value is owned cleanly.
    Ok(match normalized {
        "eBCD_P" => "eBCD_P",
        "eBCD_UP" => "eBCD_UP",
        "e1C" => "e1C",
        "e2C" => "e2C",
        "eSM" => "eSM",
        "eUTF_8" => "eUTF_8",
        "eUCS_2" => "eUCS_2",
        "eIEEE754" => "eIEEE754",
        "eISO_8859_1" => "eISO_8859_1",
        "eISO_8859_2" => "eISO_8859_2",
        "eWINDOWS_1252" => "eWINDOWS_1252",
        _ => "eNONE",
    })
}

pub fn db_diag_coded_type(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let ty = enums::edb_diag_coded_type(s.u8()? as u32)?;
    o.set("type", ty);
    if ty == "eMIN_MAX_LENGTH_TYPE" {
        o.set("max_length", s.numeric(4, false)?);
        o.set("min_length", s.numeric(4, false)?);
        o.set("termination", enums::edb_termination(s.u8()? as u32)?);
    } else {
        o.set("bit_length", s.numeric(4, false)?);
    }
    if ty == "eSTANDARD_LENGTH_TYPE" {
        o.set("bit_mask", common::load_bytefield(s)?);
    }
    let edb = s.u8()? as u32;
    let base = enums::edb_data_type(edb)?;
    o.set("base_data_type", base);
    o.set(
        "base_data_type_as_mcd_data_type",
        enums::mcd_data_type(enums::map_edb_data_type_to_mcd_data_type(edb)?)?,
    );
    let encoding = enums::edb_encoding(s.u8()? as u32)?;
    o.set("encoding", init_encoding(base, encoding)?);
    o.set("is_high_low_byte_order", s.u8()? != 0);
    o.set("is_condensed", s.u8()? != 0);
    if ty == "ePARAM_LENGTH_INFO_TYPE" {
        o.set("length_key_parameter", opt(s)?);
    }
    Ok(o.into())
}

pub fn db_physical_type(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let edb = s.u8()? as u32;
    o.set(
        "base_data_type",
        enums::edb_data_type(enums::map_edb_physical_data_type_to_edb_data_type(edb)?)?,
    );
    o.set(
        "base_data_type_as_mcd_data_type",
        enums::mcd_data_type(enums::map_edb_physical_data_type_to_mcd_data_type(edb)?)?,
    );
    let precision_available = s.numeric(1, false)? != 0;
    o.set("is_precision_available", precision_available);
    if precision_available {
        o.set("precision", s.numeric(2, false)?);
    }
    o.set("display_radix", s.u8()? as i64);
    Ok(o.into())
}

// ──────────────────────────────────── DOP ────────────────────────────────────

pub fn db_dop_field(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    if s.u8()? == 0 {
        o.set("structure_ref", common::load_reference(s, false, false)?);
    } else {
        o.set(
            "env_data_desc_ref",
            common::load_reference(s, false, false)?,
        );
    }
    Ok(o.into())
}

pub fn db_dop_simple_base(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("compu_method", opt(s)?);
    o.set("diag_coded_type", opt(s)?);
    o.set("physical_type", opt(s)?);
    for key in ["phys_to_coded_index_map", "coded_to_phys_index_map"] {
        let count = s.numeric(2, false)?;
        let mut list = Vec::new();
        for _ in 0..count {
            let mut item = Object::new();
            item.set("map_key", s.numeric(4, false)?);
            item.set("item", s.numeric(2, false)?);
            list.push(item.into());
        }
        o.set(key, list);
    }
    for key in [
        "units_ref",
        "internal_constraint_ref",
        "physical_constraint_ref",
    ] {
        let v = if s.u8()? != 0 {
            common::load_reference(s, false, false)?
        } else {
            Value::Null
        };
        o.set(key, v);
    }
    Ok(o.into())
}

pub fn db_dop_dtc(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let count = s.numeric(2, false)?;
    let mut map = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("map_key", s.numeric(4, false)?);
        item.set("reference", common::load_reference(s, false, false)?);
        map.push(item.into());
    }
    o.set("diag_trouble_codes_ref_map", map);
    let ref_counter = s.numeric(2, false)?;
    if ref_counter != 0 {
        return Err(ObjError::assert(
            "DB_DOP_DTC",
            format!("ref counter is {ref_counter}"),
        ));
    }
    o.set("compu_method", opt(s)?);
    o.set("diag_coded_type", opt(s)?);
    o.set("physical_type", opt(s)?);
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    o.set("unique_object_identifier", s.ascii_string()?);
    o.set("long_name_id", s.ascii_string()?);
    o.set("description_id", s.ascii_string()?);
    Ok(o.into())
}

// ───────────────────────────────── PARAMETERS ────────────────────────────────

pub fn mcd_db_parameter(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("description", s.unicode_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("short_name", s.ascii_string()?);
    o.set("some_id", s.ascii_string()?);
    o.set("long_name_id", s.ascii_string()?);
    o.set("unique_object_id", s.ascii_string()?);
    o.set("bit_position", s.numeric(1, false)?);
    o.set("byte_position", s.numeric(4, false)?);
    let flags = s.u8()?;
    o.set("default_mcd_value", Value::Null);
    if flags & 0x01 != 0 {
        o.set("default_mcd_value", common::load_mcd_value(s)?);
    }
    o.set("display_level", s.numeric(4, false)?);
    o.set("semantic", Value::Null);
    if flags & 0x02 != 0 {
        o.set("semantic", s.ascii_string()?);
    }
    o.set("sys_param", s.ascii_string()?);
    o.set(
        "mcd_parameter_type",
        enums::mcd_parameter_type(0x7000 + s.u8()? as u32)?,
    );
    o.set("layer_id", Value::Null);
    let layer_id = s.u8()?;
    if layer_id != 0xFF {
        o.set("layer_id", layer_id as i64);
    }
    o.set("diag_coded_type", Value::Null);
    if flags & 0x04 != 0 {
        o.set("diag_coded_type", opt(s)?);
    }
    o.set("db_object_ref", Value::Null);
    if flags & 0x08 != 0 {
        o.set("db_object_ref", common::load_reference(s, false, false)?);
    }
    if flags & 0x10 != 0 {
        return Err(ObjError::assert("MCD_DB_PARAMETER", "flag 1<<4 set"));
    }
    o.set("is_byte_pos_available", flags & 0x20 != 0);
    if flags & 0x40 != 0 {
        return Err(ObjError::assert("MCD_DB_PARAMETER", "flag 1<<6 set"));
    }
    o.set("is_protocol_parameter", flags & 0x80 != 0);
    if o.get("mcd_parameter_type").and_then(Value::as_str) == Some("eNRC_CONST") {
        return Err(ObjError::assert("MCD_DB_PARAMETER", "is eNRC_CONST"));
    }
    Ok(o.into())
}

pub fn mcd_db_parameter_simple(s: &mut DbStream) -> Result<Value> {
    mcd_db_parameter(s)
}

pub fn mcd_db_matching_request_parameter(s: &mut DbStream) -> Result<Value> {
    let mut o = mcd_db_parameter(s)?.into_obj();
    o.set("request_byte_position", s.numeric(4, false)?);
    o.set("byte_length", s.numeric(4, false)?);
    Ok(o.into())
}

pub fn mcd_db_protocol_parameter(s: &mut DbStream) -> Result<Value> {
    let mut o = mcd_db_parameter(s)?.into_obj();
    o.set("protocol_parameter_class", s.u16()? as i64);
    o.set("protocol_parameter_type", s.u16()? as i64);
    o.set("parameters", opt(s)?);
    o.set("protocol_stack_short_name", s.ascii_string()?);
    o.set("protocol_short_name", s.ascii_string()?);
    o.set("protocol_parameter_usage", s.u16()? as i64);
    Ok(o.into())
}

pub fn mcd_db_parameter_struct_field(s: &mut DbStream) -> Result<Value> {
    mcd_db_protocol_parameter(s)
}

pub fn mcd_db_parameter_tablestruct(s: &mut DbStream) -> Result<Value> {
    let mut o = mcd_db_parameter(s)?.into_obj();
    o.set("key_param_short_name", s.ascii_string()?);
    o.set("table_ref", common::load_attributed_reference(s)?);
    Ok(o.into())
}

pub fn mcd_db_parameter_table_key(s: &mut DbStream) -> Result<Value> {
    let mut o = mcd_db_parameter(s)?.into_obj();
    o.set("table", opt(s)?);
    if !present(o.get("table").unwrap()) {
        o.set("table_ref", common::load_attributed_reference(s)?);
    }
    o.set("is_table_row_reference", s.u8()? != 0);
    o.set("string", s.ascii_string()?);
    Ok(o.into())
}

pub fn mcd_db_parameter_structure(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("long_name_id", s.ascii_string()?);
    o.set("description", s.unicode_string()?);
    o.set("description_id", s.ascii_string()?);
    o.set("unique_object_id", s.ascii_string()?);
    o.set("byte_size", s.numeric(2, false)?);
    o.set("parameters", opt(s)?);
    Ok(o.into())
}

pub fn mcd_db_parameter_multiplexer(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("byte_position", s.numeric(4, false)?);
    o.set("switch_key", opt(s)?);
    o.set("cases", opt(s)?);
    o.set("default_case", opt(s)?);
    Ok(o.into())
}

pub fn mcd_db_parameter_static_field(s: &mut DbStream) -> Result<Value> {
    let mut o = db_dop_field(s)?.into_obj();
    o.set("fixed_number_of_items", s.numeric(4, false)?);
    o.set("item_byte_size", s.numeric(4, false)?);
    Ok(o.into())
}

pub fn mcd_db_parameter_end_of_pdu_field(s: &mut DbStream) -> Result<Value> {
    let mut o = db_dop_field(s)?.into_obj();
    o.set("max_number_of_items", s.numeric(4, false)?);
    o.set("min_number_of_items", s.numeric(4, false)?);
    Ok(o.into())
}

pub fn mcd_db_parameter_dynamic_length_field(s: &mut DbStream) -> Result<Value> {
    let mut o = db_dop_field(s)?.into_obj();
    o.set("first_item_offset", s.numeric(4, false)?);
    o.set(
        "determine_number_of_items_dop_ref",
        common::load_reference(s, false, false)?,
    );
    o.set(
        "determine_number_of_items_byte_position",
        s.numeric(4, false)?,
    );
    o.set("determine_number_of_items_bit_position", s.u8()? as i64);
    Ok(o.into())
}

pub fn mcd_db_parameter_dynamic_endmarker_field(s: &mut DbStream) -> Result<Value> {
    let mut o = db_dop_field(s)?.into_obj();
    o.set("termination_value", s.ascii_string()?);
    o.set("dop_base_ref", common::load_reference(s, false, false)?);
    Ok(o.into())
}

pub fn mcd_db_parameter_env_data(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("byte_length", s.numeric(2, false)?);
    o.set("parameters", opt(s)?);
    Ok(o.into())
}

pub fn mcd_db_parameter_env_data_desc(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let path_available = s.u8()?;
    o.set(
        "is_parameter_short_name_path_available",
        path_available as i64,
    );
    if path_available != 0 {
        o.set("parameter_short_name_path", s.ascii_string()?);
    } else {
        o.set("parameter_name", s.ascii_string()?);
    }
    o.set("env_data_desc", opt(s)?);
    if !present(o.get("env_data_desc").unwrap()) {
        return Err(ObjError::assert(
            "MCD_DB_PARAMETER_ENV_DATA_DESC",
            "db environment data not set",
        ));
    }
    o.set("byte_length", s.numeric(2, false)?);
    Ok(o.into())
}

pub fn mcd_db_table_parameter(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("key", s.unicode_string()?);
    o.set("audience_state", opt(s)?);
    o.set("disabled_additional_audiences", Value::Null);
    if s.u8()? != 0 {
        return Err(ObjError::assert(
            "MCD_DB_TABLE_PARAMETER",
            "disabled_additional_audiences present",
        ));
    }
    o.set("enabled_additional_audiences", Value::Null);
    if s.u8()? != 0 {
        return Err(ObjError::assert(
            "MCD_DB_TABLE_PARAMETER",
            "enabled_additional_audiences present",
        ));
    }
    o.set("parameter", embed(s, mcd_db_parameter, "MCD_DB_PARAMETER")?);
    // Two trailing "named streams" (A = isApiExecutable, B = preconStateRefs);
    // the byte sequences are fixed across all known projects.
    const A_AND_B: &[u8] = &[
        0x23, 0x3E, 0x00, 0x41, 0x01, 0x23, 0x3E, 0x01, 0x23, 0x3C, 0x00, 0x42, 0x00, 0x00, 0x23,
        0x3E, 0x01,
    ];
    const A_ONLY: &[u8] = &[0x23, 0x3E, 0x00, 0x41, 0x01, 0x23, 0x3E, 0x01];
    match s.remaining() {
        20 => {
            if s.read(17)? != A_AND_B {
                return Err(ObjError::assert(
                    "MCD_DB_TABLE_PARAMETER",
                    "unexpected named streams (A,B)",
                ));
            }
        }
        11 => {
            if s.read(8)? != A_ONLY {
                return Err(ObjError::assert(
                    "MCD_DB_TABLE_PARAMETER",
                    "unexpected named stream (A)",
                ));
            }
        }
        n => {
            return Err(ObjError::assert(
                "MCD_DB_TABLE_PARAMETER",
                format!("unexpected named-stream length {n}"),
            ))
        }
    }
    o.set("is_api_executable", true);
    o.set("pre_condition_state_refs", Value::Null);
    Ok(o.into())
}

// ────────────────────────── REQUEST / RESPONSE / DIAG-COM ────────────────────

pub fn mcd_db_request(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    o.set("id", s.ascii_string()?);
    o.set("long_name_id", s.ascii_string()?);
    let s3 = s.ascii_string()?;
    if s3.is_some() {
        return Err(ObjError::assert(
            "MCD_DB_REQUEST",
            format!("not None: {s3:?}"),
        ));
    }
    o.set("request_parameters", opt(s)?);
    if s.u8()? != 0 {
        return Err(ObjError::assert("MCD_DB_REQUEST", "SDGs present"));
    }
    Ok(o.into())
}

pub fn mcd_db_response(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    o.set("unique_object_id", s.ascii_string()?);
    o.set("long_name_id", s.ascii_string()?);
    let s3 = s.ascii_string()?;
    if s3.is_some() {
        return Err(ObjError::assert(
            "MCD_DB_RESPONSE",
            format!("not None: {s3:?}"),
        ));
    }
    o.set("response_parameters", opt(s)?);
    o.set("response_type", enums::mcd_response_type(s.u16()? as u32)?);
    if s.u8()? != 0 {
        return Err(ObjError::assert("MCD_DB_RESPONSE", "SDGs present"));
    }
    Ok(o.into())
}

pub fn mcd_db_diag_com_primitive(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("id", s.ascii_string()?);
    o.set("long_name_id", s.ascii_string()?);
    o.set("unique_object_id", s.ascii_string()?);
    o.set("description", s.unicode_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("short_name", s.ascii_string()?);
    if s.u8()? != 0 {
        o.set("request_ref", common::load_reference(s, false, false)?);
    }
    let coll = RefKind::Reference {
        third_string: false,
    };
    o.set(
        "positive_response_ref_collection",
        common::load_named_reference_collection(s, coll)?,
    );
    o.set(
        "negative_response_ref_collection",
        common::load_named_reference_collection(s, coll)?,
    );
    o.set(
        "functional_class_ref_collection",
        common::load_named_reference_collection(s, coll)?,
    );
    o.set("semantic", s.ascii_string()?);
    o.set(
        "transmission_mode",
        enums::mcd_transmission_mode(s.u16()? as u32)?,
    );
    o.set("is_api_executable", s.u8()? != 0);
    o.set("is_no_operataion", s.u8()? != 0);
    o.set("diagnostic_class", s.u8()? as i64);
    o.set(
        "ecu_state_transition_ref_collection",
        common::load_named_reference_collection(s, coll)?,
    );
    o.set(
        "ecu_state_ref_collection",
        common::load_named_reference_collection(s, coll)?,
    );
    let has_suppress = s.u8()? != 0;
    o.set("has_suppress_positive_response_capability", has_suppress);
    if has_suppress {
        o.set("bytefield", common::load_bytefield(s)?);
        let path = s.u8()? != 0;
        o.set(
            "has_positive_response_suppression_parameter_short_name_path",
            path,
        );
        if path {
            o.set(
                "positive_response_suppression_parameter_short_name_path",
                s.ascii_string()?,
            );
        } else {
            o.set(
                "positive_response_suppression_parameter_short_name",
                s.ascii_string()?,
            );
        }
    }
    Ok(o.into())
}

pub fn mcd_db_data_primitive(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("access_level", opt(s)?);
    o.set("audience_state", opt(s)?);
    o.set(
        "repetition_mode",
        enums::mcd_repetition_mode(0x6600 + s.u8()? as u32)?,
    );
    o.set(
        "related_data_primitives",
        common::load_named_reference_collection(s, RefKind::DiagCom)?,
    );
    let status = s.u8()?;
    let default = RefKind::Reference {
        third_string: false,
    };
    o.set("disabled_additional_audiences", Value::Null);
    if status & 1 != 0 {
        o.set(
            "disabled_additional_audiences",
            common::load_named_reference_collection(s, default)?,
        );
    }
    o.set("enabled_additional_audiences", Value::Null);
    if status & 2 != 0 {
        o.set(
            "enabled_additional_audiences",
            common::load_named_reference_collection(s, default)?,
        );
    }
    if status & 4 != 0 {
        o.set(
            "special_data_group_refs",
            common::load_sdg_reference_collection(s)?,
        );
    }
    o.set(
        "diag_com_primitive",
        embed(s, mcd_db_diag_com_primitive, "MCD_DB_DIAG_COM_PRIMITIVE")?,
    );
    Ok(o.into())
}

pub fn mcd_db_diag_service(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let count = s.numeric(2, false)?;
    let mut items = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("string", s.ascii_string()?);
        item.set("service_protocol_parameters", opt(s)?);
        items.push(item.into());
    }
    o.set("items", items);
    o.set("runtime_mode", enums::mcd_runtime_mode(s.u16()? as u32)?);
    o.set("is_multiple", s.u8()? != 0);
    o.set(
        "data_primitive",
        embed(s, mcd_db_data_primitive, "MCD_DB_DATA_PRIMITIVE")?,
    );
    Ok(o.into())
}

pub fn mcd_db_service(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set(
        "repetition_mode",
        enums::mcd_addressing_mode(0x6000 + s.u8()? as u32)?,
    );
    o.extend(mcd_db_diag_service(s)?.into_obj());
    Ok(o.into())
}

pub fn mcd_db_startcommunication(s: &mut DbStream) -> Result<Value> {
    let mut o = mcd_db_diag_com_primitive(s)?.into_obj();
    let count = s.numeric(2, false)?;
    let mut list = Vec::new();
    for _ in 0..count {
        list.push(Value::from(s.ascii_string()?));
    }
    o.set("service_protocol_parameters", list);
    Ok(o.into())
}

pub fn mcd_db_stopcommunication(s: &mut DbStream) -> Result<Value> {
    mcd_db_startcommunication(s)
}

// ──────────────────────────────────── JOBS ───────────────────────────────────

pub fn mcd_db_job(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("major", s.numeric(4, false)?);
    o.set("minor", s.numeric(4, false)?);
    o.set("revision", s.numeric(4, false)?);
    o.set("db_code_informations", opt(s)?);
    o.set("is_reduced_result_enabled", s.u8()? != 0);
    o.set(
        "data_primitive",
        embed(s, mcd_db_data_primitive, "MCD_DB_DATA_PRIMITIVE")?,
    );
    Ok(o.into())
}

pub fn mcd_db_flash_job(s: &mut DbStream) -> Result<Value> {
    mcd_db_job(s)
}

pub fn mcd_db_single_ecu_job(s: &mut DbStream) -> Result<Value> {
    mcd_db_job(s)
}

// ──────────────────────────────────── DTC ────────────────────────────────────

pub fn mcd_db_diag_trouble_code(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("label", s.ascii_string()?);
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.ascii_string()?);
    o.set("description", s.unicode_string()?);
    o.set("level", s.numeric(4, false)?);
    o.set("trouble_code", s.numeric(4, false)?);
    if s.u8()? != 0 {
        o.set(
            "special_data_group_refs",
            common::load_sdg_reference_collection(s)?,
        );
    }
    o.set("trouble_code_text", s.ascii_string()?);
    Ok(o.into())
}

// ───────────────────────────────── ENV DATA ──────────────────────────────────

pub fn mcd_db_env_data_desc(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let s1 = s.unicode_string()?;
    if s1.is_some() {
        return Err(ObjError::assert(
            "MCD_DB_ENV_DATA_DESC",
            format!("s1: {s1:?}"),
        ));
    }
    o.set("long_name", s.unicode_string()?);
    o.set("short_name", s.ascii_string()?);
    for which in ["s4", "s5", "s6"] {
        let v = s.ascii_string()?;
        if v.is_some() {
            return Err(ObjError::assert(
                "MCD_DB_ENV_DATA_DESC",
                format!("{which}: {v:?}"),
            ));
        }
    }
    let count = s.numeric(2, false)?;
    let mut map = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("key", s.numeric(4, false)?);
        item.set("string", s.ascii_string()?);
        map.push(item.into());
    }
    o.set("env_data_param_map", map);
    if s.u8()? != 0 {
        o.set("all_value_db_env_data_param", opt(s)?);
    }
    let count = s.numeric(2, false)?;
    let mut params = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("string", s.ascii_string()?);
        item.set("param", opt(s)?);
        let vcount = s.numeric(4, false)?;
        let mut vec = Vec::new();
        for _ in 0..vcount {
            vec.push(Value::Int(s.numeric(4, false)?));
        }
        item.set("vector", vec);
        params.push(item.into());
    }
    o.set("env_data_params", params);
    Ok(o.into())
}

// ─────────────────────────────────── TABLE ───────────────────────────────────

pub fn mcd_db_table(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let s1 = s.ascii_string()?;
    if s1.is_some() {
        return Err(ObjError::assert("MCD_DB_TABLE", format!("s1: {s1:?}")));
    }
    o.set("some_id", s.ascii_string()?);
    o.set("object_id", s.ascii_string()?);
    o.set("description", s.unicode_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("short_name", s.ascii_string()?);
    let count = s.numeric(4, false)?;
    let mut map = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("map_key", s.unicode_string()?);
        let mut named = Object::new();
        named.set("object_id", s.ascii_string()?);
        named.set("pool_id", s.ascii_string()?);
        named.set("short_name", s.ascii_string()?);
        item.set("reference", named);
        map.push(item.into());
    }
    o.set("table_key_map", map);
    o.set("semantic", s.ascii_string()?);
    o.set(
        "diag_com_primitives_refs",
        common::load_named_reference_collection(s, RefKind::DiagCom)?,
    );
    if s.u8()? != 0 {
        o.set("dop_simple_ref", common::load_reference(s, false, false)?);
    }
    if s.u8()? != 0 {
        return Err(ObjError::assert("MCD_DB_TABLE", "SDGs present"));
    }
    Ok(o.into())
}

// ─────────────────────────── MATCHING / variant ident ────────────────────────

pub fn mcd_db_matching_parameter(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set(
        "diag_com_primitive_ref",
        common::load_diag_com_reference(s)?,
    );
    if s.u8()? != 0 {
        o.set("response_parameter_short_name_path", s.ascii_string()?);
    } else {
        o.set("response_parameter_name", s.ascii_string()?);
    }
    o.set("expected_value_string", s.unicode_string()?);
    Ok(o.into())
}

pub fn mcd_db_matching_pattern(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("matching_parameters", opt(s)?);
    Ok(o.into())
}

// ──────────────────────────────────── UNIT ───────────────────────────────────

pub fn mcd_db_unit(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    o.set("unique_object_id", s.ascii_string()?);
    o.set("long_name_id", s.ascii_string()?);
    let s6 = s.ascii_string()?;
    if s6.is_some() {
        return Err(ObjError::assert("MCD_DB_UNIT", format!("s6: {s6:?}")));
    }
    o.set("display_name", s.unicode_string()?);
    o.set("factor_si_to_unit", s.f64()?);
    o.set("offset_si_to_unit", s.f64()?);
    o.set("physical_dimension", opt(s)?);
    o.set("unit_group_refs", Value::Null);
    if s.u8()? != 0 {
        let coll = RefKind::Reference {
            third_string: false,
        };
        o.set(
            "unit_group_refs",
            common::load_named_reference_collection(s, coll)?,
        );
    }
    Ok(o.into())
}

pub fn mcd_db_unit_group(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    for which in ["s4", "s5", "s6"] {
        let v = s.ascii_string()?;
        if v.is_some() {
            return Err(ObjError::assert(
                "MCD_DB_UNIT_GROUP",
                format!("{which}: {v:?}"),
            ));
        }
    }
    o.set("category", enums::mcd_unit_group_category(s.u16()? as u32)?);
    o.set(
        "ref_collection",
        common::load_named_reference_collection(
            s,
            RefKind::Reference {
                third_string: false,
            },
        )?,
    );
    Ok(o.into())
}

pub fn mcd_db_physical_dimension(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    o.set("unique_object_id", s.ascii_string()?);
    o.set("long_name_id", s.ascii_string()?);
    let s6 = s.ascii_string()?;
    if s6.is_some() {
        return Err(ObjError::assert(
            "MCD_DB_PHYSICAL_DIMENSION",
            format!("s6: {s6:?}"),
        ));
    }
    for key in [
        "length_exponent",
        "mass_exponent",
        "time_exponent",
        "current_exponent",
        "temperature_exponent",
        "molar_amount_exponent",
        "luminous_intensity_exponent",
    ] {
        o.set(key, s.numeric(4, true)?);
    }
    Ok(o.into())
}

// ──────────────────────────── ECU / variant / layer ──────────────────────────

pub fn mcd_db_ecu(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    let s4 = s.ascii_string()?;
    if s4.is_some() {
        return Err(ObjError::assert("MCD_DB_ECU", format!("s4: {s4:?}")));
    }
    o.set("long_name_id", s.ascii_string()?);
    o.set("description_id", s.ascii_string()?);
    let count = s.numeric(2, false)?;
    let mut refs = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("name", s.ascii_string()?);
        let mut reference = Object::new();
        reference.set("object_id", s.ascii_string()?);
        reference.set("pool_id", s.ascii_string()?);
        reference.set("access_key", opt(s)?);
        item.set("reference", reference);
        refs.push(item.into());
    }
    o.set("location_refs", refs);
    Ok(o.into())
}

pub fn mcd_db_ecu_base_variant(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set(
        "ecu_variant_ref_collection",
        common::load_named_reference_collection(
            s,
            RefKind::Reference {
                third_string: false,
            },
        )?,
    );
    let count = s.numeric(2, false)?;
    let mut patterns = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("short_name", s.ascii_string()?);
        item.set("items", opt(s)?);
        patterns.push(item.into());
    }
    o.set("matching_patterns", patterns);
    o.set("ecu", embed(s, mcd_db_ecu, "MCD_DB_ECU")?);
    Ok(o.into())
}

pub fn mcd_db_ecu_variant(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set(
        "ecu_base_variant_ref",
        common::load_reference(s, false, false)?,
    );
    o.set("matching_patterns", opt(s)?);
    o.set("ecu", embed(s, mcd_db_ecu, "MCD_DB_ECU")?);
    Ok(o.into())
}

pub fn mcd_db_functional_group(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set(
        "group_member_ref_collection",
        common::load_named_reference_collection(
            s,
            RefKind::Reference {
                third_string: false,
            },
        )?,
    );
    o.set("ecu", embed(s, mcd_db_ecu, "MCD_DB_ECU")?);
    Ok(o.into())
}

pub fn mcd_db_functional_class(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let (s1, s2, s3) = (s.ascii_string()?, s.ascii_string()?, s.ascii_string()?);
    if s1.is_some() || s2.is_some() || s3.is_some() {
        return Err(ObjError::assert(
            "MCD_DB_FUNCTIONAL_CLASS",
            format!("not None: {s1:?} {s2:?} {s3:?}"),
        ));
    }
    o.set("description", s.unicode_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("short_name", s.ascii_string()?);
    o.set(
        "data_primitive_refs",
        common::load_named_reference_collection(s, RefKind::DiagCom)?,
    );
    Ok(o.into())
}

pub fn db_layer_data(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("layer_id", s.ascii_string()?);
    o.set("unk_string", s.ascii_string()?);
    o.set("protocol_type", s.ascii_string()?);
    o.set("protocol_stack_short_name", s.ascii_string()?);
    o.set("com_param_spec_pool_id", s.ascii_string()?);
    let loc = enums::mcd_location_type(s.u16()? as u32)?;
    o.set("mcd_location_type", loc);
    match loc {
        "eECU_BASE_VARIANT" => o.set(
            "ecu_base_variant_ref",
            common::load_reference(s, false, false)?,
        ),
        "eECU_VARIANT" => o.set("ecu_variant_ref", common::load_reference(s, false, false)?),
        "eFUNCTIONAL_GROUP" => o.set(
            "functional_group_ref",
            common::load_reference(s, false, false)?,
        ),
        _ => {}
    }
    o.set(
        "diag_com_refs",
        common::load_string_to_reference_map(s, false, true, false)?,
    );
    o.set("dtc_dops", common::load_ascii_string_vector(s)?);
    o.set(
        "dop_refs_map",
        common::load_string_to_reference_map(s, false, false, false)?,
    );
    o.set(
        "table_refs_map",
        common::load_string_to_reference_map(s, true, false, false)?,
    );
    o.set(
        "request_refs_map",
        common::load_string_to_reference_map(s, false, false, false)?,
    );
    o.set(
        "global_negative_response_refs_map",
        common::load_string_to_reference_map(s, false, false, false)?,
    );
    o.set(
        "functional_class_refs_map",
        common::load_string_to_reference_map(s, false, false, false)?,
    );
    let count = s.numeric(2, false)?;
    let mut fcdp = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("string", s.ascii_string()?);
        item.set(
            "map",
            common::load_string_to_reference_map(s, false, true, false)?,
        );
        fcdp.push(item.into());
    }
    o.set("functional_class_data_primitive_refs_map", fcdp);
    for name in ["ecu_state_chart", "sub_component", "additional_audience"] {
        let m = common::load_string_to_reference_map(s, false, false, false)?;
        if !m.as_list().is_some_and(|l| l.is_empty()) {
            return Err(ObjError::assert(
                "DB_LAYER_DATA",
                format!("{name}_ref_map not 0"),
            ));
        }
    }
    let count = s.numeric(2, false)?;
    let mut env = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("map_key", s.ascii_string()?);
        item.set("env_data_desc", opt(s)?);
        env.push(item.into());
    }
    o.set("env_data_descs_map", env);
    o.set("parent_layers_vector", common::load_ascii_string_vector(s)?);
    o.set(
        "shared_data_parent_layers_vector",
        common::load_ascii_string_vector(s)?,
    );
    // ODX PARENT-REF removals, keyed by parent pool id. `unk_map1` is empty
    // in all known data.
    o.set("not_inherited_dops_map", common::load_string_vector_map(s)?);
    o.set("unk_map1", common::load_string_vector_map(s)?);
    o.set(
        "not_inherited_diag_coms_map",
        common::load_string_vector_map(s)?,
    );
    o.set(
        "not_inherited_glob_neg_responses_map",
        common::load_string_vector_map(s)?,
    );
    o.set(
        "unit_group_refs_map",
        common::load_string_to_reference_map(s, false, false, false)?,
    );
    o.set(
        "unit_refs_map",
        common::load_string_to_reference_map(s, false, false, false)?,
    );
    let count = s.numeric(2, false)?;
    let mut pp = Vec::new();
    for _ in 0..count {
        pp.push(opt(s)?);
    }
    o.set("protocol_parameters", pp);
    s.u8()?; // discarded
    if s.u8()? != 0 {
        return Err(ObjError::assert(
            "DB_LAYER_DATA",
            "special_data_group_refs not 0",
        ));
    }
    let m = common::load_string_to_reference_map(s, false, false, false)?;
    if !m.as_list().is_some_and(|l| l.is_empty()) {
        return Err(ObjError::assert(
            "DB_LAYER_DATA",
            "db_diag_com_object_ref_map not 0",
        ));
    }
    Ok(o.into())
}

pub fn db_project_data(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let count = s.numeric(2, false)?;
    let mut locs = Vec::new();
    for _ in 0..count {
        locs.push(mcd_db_location_references(s)?);
    }
    o.set("location_refs", locs);
    o.set(
        "functional_group_ref",
        common::load_reference(s, true, false)?,
    );
    o.set(
        "ecu_base_variant_ref",
        common::load_reference(s, true, false)?,
    );
    o.set(
        "ecu_variant_ref_collection",
        common::load_named_reference_collection(
            s,
            RefKind::Reference {
                third_string: false,
            },
        )?,
    );
    o.set("ecu_variant_ref", common::load_reference(s, true, false)?);
    o.set("string1", s.ascii_string()?);
    o.set("string2", s.ascii_string()?);
    o.set("string3", s.ascii_string()?);
    o.set("functional_groups", common::load_ascii_string_vector(s)?);
    let count = s.numeric(2, false)?;
    let mut evs = Vec::new();
    for _ in 0..count {
        evs.push(opt(s)?);
    }
    o.set("ecu_variants", evs);
    Ok(o.into())
}

pub fn mcd_db_location_references(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("object_id", s.ascii_string()?);
    o.set("pool_id", s.ascii_string()?);
    let count = s.u8()?;
    let mut keys = Vec::new();
    for _ in 0..count {
        keys.push(load_object(s)?);
    }
    o.set("access_keys", keys);
    Ok(o.into())
}

pub fn mcd_db_logical_link(s: &mut DbStream) -> Result<Value> {
    fn string_to_object_map(s: &mut DbStream) -> Result<Value> {
        let count = s.numeric(2, false)?;
        let mut list = Vec::new();
        for _ in 0..count {
            let mut item = Object::new();
            item.set("map_key", s.ascii_string()?);
            item.set("object", opt(s)?);
            list.push(item.into());
        }
        Ok(Value::List(list))
    }
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    o.set("unique_object_id", s.ascii_string()?);
    o.set("long_name_id", s.ascii_string()?);
    o.set("description_id", s.ascii_string()?);
    o.set("protocol_short_name", s.ascii_string()?);
    o.set("base_variant_id", s.ascii_string()?);
    o.set("functional_group_id", s.ascii_string()?);
    o.set("protocol_type", s.ascii_string()?);
    let _logical_link_refs = s.numeric(2, false)?; // warned-on but tolerated
    o.set(
        "physical_vehicle_link_or_interface_ref",
        common::load_reference(s, true, false)?,
    );
    o.set("gateway_mode", enums::mcd_gateway_mode(s.u16()? as u32)?);
    o.set("accessed_via_gateway", s.u8()? != 0);
    o.set("link_com_params_map", string_to_object_map(s)?);
    o.set("link_complex_com_params_map", string_to_object_map(s)?);
    Ok(o.into())
}

pub fn db_com_param_spec(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let num = s.numeric(2, false)?;
    let mut map = Vec::new();
    for _ in 0..num {
        let mut item = Object::new();
        item.set("string", s.ascii_string()?);
        let count = s.numeric(2, false)?;
        let mut refs = Vec::new();
        for _ in 0..count {
            refs.push(common::load_reference(s, false, false)?);
        }
        item.set("request_parameters_refs", refs);
        map.push(item.into());
    }
    o.set("protocol_stack_map", map);
    Ok(o.into())
}

pub fn db_vehicle_info_data(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set(
        "vehicle_information_refs",
        common::load_string_to_reference_map(s, false, false, false)?,
    );
    if s.numeric(2, false)? != 0 {
        return Err(ObjError::assert("DB_VEHICLE_INFO_DATA", "counter not 0"));
    }
    Ok(o.into())
}

// ──────────────────────────── vehicle info / connectors ──────────────────────

fn three_nones(s: &mut DbStream, object: &'static str) -> Result<()> {
    let (s1, s2, s3) = (s.ascii_string()?, s.ascii_string()?, s.ascii_string()?);
    if s1.is_some() || s2.is_some() || s3.is_some() {
        return Err(ObjError::assert(
            object,
            format!("not None: {s1:?} {s2:?} {s3:?}"),
        ));
    }
    Ok(())
}

pub fn mcd_db_vehicle_information(s: &mut DbStream) -> Result<Value> {
    three_nones(s, "MCD_DB_VEHICLE_INFORMATION")?;
    let mut o = Object::new();
    o.set("description", s.unicode_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("short_name", s.ascii_string()?);
    o.set(
        "logical_links",
        common::load_named_reference_collection(s, RefKind::Attributed)?,
    );
    o.set(
        "physical_vehicle_links_or_interfaces",
        common::load_named_reference_collection(s, RefKind::Reference { third_string: true })?,
    );
    o.set("vehicle_connectors", opt(s)?);
    Ok(o.into())
}

pub fn mcd_db_vehicle_connector(s: &mut DbStream) -> Result<Value> {
    three_nones(s, "MCD_DB_VEHICLE_CONNECTOR")?;
    let mut o = Object::new();
    o.set("description", s.unicode_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("short_name", s.ascii_string()?);
    o.set("connector_pins", opt(s)?);
    Ok(o.into())
}

pub fn mcd_db_vehicle_connector_pin(s: &mut DbStream) -> Result<Value> {
    three_nones(s, "MCD_DB_VEHICLE_CONNECTOR_PIN")?;
    let mut o = Object::new();
    o.set("description", s.unicode_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("short_name", s.ascii_string()?);
    o.set("pin_number", s.numeric(2, false)?);
    // `get_MCDConnectorPinType` validates but (missing `return`) always yields
    // `None`; replicated faithfully.
    enums::validate_connector_pin_type(s.u16()? as u32)?;
    o.set("pin_type", Value::Null);
    Ok(o.into())
}

pub fn mcd_db_physical_vehicle_link_or_interface(s: &mut DbStream) -> Result<Value> {
    three_nones(s, "MCD_DB_PHYSICAL_VEHICLE_LINK_OR_INTERFACE")?;
    let mut o = Object::new();
    o.set("description", s.unicode_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("short_name", s.ascii_string()?);
    o.set("type", s.ascii_string()?);
    o.set("vehicle_connector_pins", opt(s)?);
    Ok(o.into())
}

// ───────────────────────────────── access / SDG ──────────────────────────────

pub fn mcd_access_key(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("ecu_base_variant", s.ascii_string()?);
    o.set("ecu_base_variant_id", s.ascii_string()?);
    o.set("ecu_variant", s.ascii_string()?);
    o.set("ecu_variant_id", s.ascii_string()?);
    o.set("functional_group", s.ascii_string()?);
    o.set("multiple_ecu_job", s.ascii_string()?);
    o.set("protocol", s.ascii_string()?);
    o.set("location_type", enums::location_type(s.u16()? as u32)?);
    let var_id = s.ascii_string()?;
    let looks_like_pool = var_id.as_deref().is_some_and(|v| {
        let b = v.as_bytes();
        b.get(1) == Some(&b'.')
            && b.get(3) == Some(&b'.')
            && b.get(5) == Some(&b'@')
            && b.len() >= 3
            && b[b.len() - 3] == b'.'
    });
    if looks_like_pool {
        o.set("pool_id", var_id);
    } else {
        o.set("layer_data_object_id", var_id);
    }
    let mut key = String::new();
    let add = |key: &mut String, field: &str, value: Option<&str>| {
        if let Some(v) = value {
            if !key.is_empty() {
                key.push('.');
            }
            key.push_str(&format!("[{field}]{v}"));
        }
    };
    add(
        &mut key,
        "Protocol",
        o.get("protocol").and_then(Value::as_str),
    );
    add(
        &mut key,
        "FunctionalGroup",
        o.get("functional_group").and_then(Value::as_str),
    );
    add(
        &mut key,
        "EcuBaseVariant",
        o.get("ecu_base_variant").and_then(Value::as_str),
    );
    add(
        &mut key,
        "EcuVariant",
        o.get("ecu_variant").and_then(Value::as_str),
    );
    o.set("string", key);
    Ok(o.into())
}

pub fn mcd_audience(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    for key in [
        "supplier",
        "development",
        "manufacturing",
        "after_sales",
        "after_market",
    ] {
        o.set(key, s.u8()? as i64);
    }
    Ok(o.into())
}

pub fn mcd_db_special_data_group_caption(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let (s1, s2, s3) = (
        s.native_ascii_string()?,
        s.native_ascii_string()?,
        s.native_ascii_string()?,
    );
    if s1.is_some() || s2.is_some() || s3.is_some() {
        return Err(ObjError::assert(
            "MCD_DB_SPECIAL_DATA_GROUP_CAPTION",
            format!("not None: {s1:?} {s2:?} {s3:?}"),
        ));
    }
    o.set("description", s.native_unicode_string()?);
    o.set("long_name", s.native_unicode_string()?);
    o.set("short_name", s.native_ascii_string()?);
    Ok(o.into())
}
