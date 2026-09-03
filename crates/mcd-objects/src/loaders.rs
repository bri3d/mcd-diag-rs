//! The ~77 MCD/ODX object loaders.
//!
//! Each `fn(&mut DbStream) -> Result<Value>` parses one object body. Field
//! insertion order is significant and preserved exactly, keeping the `printer`
//! debug output stable.

use std::fmt::Write;

use crate::common::{self, RefKind};
use crate::dispatch::{
    load_object_from_stream as load_object, load_object_if_exists as opt, Loader,
};
use crate::enums;
use crate::error::{ObjError, Result};
use crate::stream::DbStream;
use crate::value::{obj, Object, Value};

/// Runs `loader` and stamps `#OBJECT_TYPE` — for objects embedded inline
/// rather than tag-prefixed.
fn embed(s: &mut DbStream, loader: Loader, type_name: &str) -> Result<Value> {
    let mut o = loader(s)?.into_obj();
    o.prepend("#OBJECT_TYPE", type_name);
    Ok(o.into())
}

/// Reads one string per label with `read` and requires every one absent.
fn expect_none<'s>(
    s: &mut DbStream<'s>,
    object: &'static str,
    labels: &[&str],
    read: impl Fn(&mut DbStream<'s>) -> Result<Option<String>>,
) -> Result<()> {
    for label in labels {
        if let Some(v) = read(s)? {
            return Err(ObjError::invariant(
                object,
                format!("{label} is set: {v:?}"),
            ));
        }
    }
    Ok(())
}

/// Three ASCII strings that are always absent.
fn three_nones(s: &mut DbStream, object: &'static str) -> Result<()> {
    expect_none(s, object, &["s1", "s2", "s3"], DbStream::ascii_string)
}

/// A presence byte, then a `DbObjectReference` if set.
fn opt_reference(s: &mut DbStream) -> Result<Option<Value>> {
    (s.u8()? != 0)
        .then(|| common::load_reference(s, false, false))
        .transpose()
}

// ─────────────────────────── structural collections ──────────────────────────

/// A `u32`-counted list of optional nested objects. Several tags share it —
/// the catalog in `dispatch` names each one.
pub fn collection_u32(s: &mut DbStream) -> Result<Value> {
    Ok(s.list(4, opt)?.into())
}

/// A `u16`-counted list of optional nested objects.
pub fn collection_u16(s: &mut DbStream) -> Result<Value> {
    Ok(s.list(2, opt)?.into())
}

// ──────────────────────────────── CASE / SWITCH ──────────────────────────────

pub fn db_case_base(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    expect_none(
        s,
        "DB_CASE_BASE",
        &["s4", "s5", "s6"],
        DbStream::ascii_string,
    )?;
    o.set("structure_dop_ref", opt_reference(s)?);
    Ok(o.into())
}

pub fn db_case(s: &mut DbStream) -> Result<Value> {
    let lower = opt(s)?;
    let upper = opt(s)?;
    if lower.is_null() || upper.is_null() {
        return Err(ObjError::invariant("DB_CASE", "need both limits"));
    }
    let mut o = obj! { "lower_limit": lower, "upper_limit": upper };
    o.extend(db_case_base(s)?.into_obj());
    Ok(o.into())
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
    let phys_to_internal = opt(s)?;
    let internal_to_phys = opt(s)?;
    let has = |base: &Value, key: &str| {
        base.as_obj()
            .and_then(|c| c.get(key))
            .is_some_and(|v| !v.is_null())
    };
    let inverse = has(&phys_to_internal, "compu_inverse_value");
    let default = has(&internal_to_phys, "compu_default_value");
    o.set("compu_category", category);
    o.set("compu_phys_to_internal", phys_to_internal);
    o.set("compu_internal_to_phys", internal_to_phys);
    if category == "eTEXTTAB" {
        if inverse {
            o.set("compu_inverse_val_id", s.ascii_string()?);
        }
        if default {
            o.set("compu_default_val_id", s.ascii_string()?);
        }
    }
    Ok(o.into())
}

pub fn db_compu_rational_coeffs(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    for key in ["numerator", "denominator"] {
        o.set(key, s.list(1, DbStream::f64)?);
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
    // Flags: 0x01 lower closed, 0x02 lower infinite; 0x10 / 0x20 likewise
    // for the upper limit.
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

/// `initEncoding` — the encoding legal for `base`; an error if the stored
/// one differs.
fn check_encoding(base: &str, encoding: &str) -> Result<()> {
    let legal = match base {
        "eDB_INT32" if matches!(encoding, "e1C" | "e2C" | "eSM") => encoding,
        "eDB_INT32" => "e2C",
        "eDB_UINT32" | "eDB_BYTEFIELD" if matches!(encoding, "eBCD_P" | "eBCD_UP") => encoding,
        "eDB_FLOAT32" | "eDB_FLOAT64" if encoding == "eIEEE754" => encoding,
        "eDB_ASCIISTRING"
            if matches!(encoding, "eISO_8859_1" | "eISO_8859_2" | "eWINDOWS_1252") =>
        {
            encoding
        }
        "eDB_ASCIISTRING" => "eISO_8859_1",
        "eDB_UTF8STRING" => "eUTF_8",
        "eDB_UNICODE2STRING" => "eUCS_2",
        _ => "eNONE",
    };
    if legal != encoding {
        return Err(ObjError::invariant(
            "DB_DIAG_CODED_TYPE",
            format!("encoding changed from {encoding} to {legal} for type {base}"),
        ));
    }
    Ok(())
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
    check_encoding(base, encoding)?;
    o.set("encoding", encoding);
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
        let map = s.list(2, |s| {
            Ok(obj! { "map_key": s.numeric(4, false)?, "item": s.numeric(2, false)? })
        })?;
        o.set(key, map);
    }
    for key in [
        "units_ref",
        "internal_constraint_ref",
        "physical_constraint_ref",
    ] {
        o.set(key, opt_reference(s)?);
    }
    Ok(o.into())
}

pub fn db_dop_dtc(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    let map = s.list(2, |s| {
        Ok(obj! {
            "map_key": s.numeric(4, false)?,
            "reference": common::load_reference(s, false, false)?,
        })
    })?;
    o.set("diag_trouble_codes_ref_map", map);
    let ref_counter = s.numeric(2, false)?;
    if ref_counter != 0 {
        return Err(ObjError::invariant(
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
    let flag = |bit: u8| flags & bit != 0;
    o.set(
        "default_mcd_value",
        flag(0x01).then(|| common::load_mcd_value(s)).transpose()?,
    );
    o.set("display_level", s.numeric(4, false)?);
    o.set(
        "semantic",
        flag(0x02).then(|| s.ascii_string()).transpose()?.flatten(),
    );
    o.set("sys_param", s.ascii_string()?);
    let parameter_type = enums::mcd_parameter_type(0x7000 + s.u8()? as u32)?;
    o.set("mcd_parameter_type", parameter_type);
    let layer_id = s.u8()?;
    o.set(
        "layer_id",
        (layer_id != 0xFF).then_some(Value::Int(layer_id as i64)),
    );
    o.set("diag_coded_type", flag(0x04).then(|| opt(s)).transpose()?);
    o.set(
        "db_object_ref",
        flag(0x08)
            .then(|| common::load_reference(s, false, false))
            .transpose()?,
    );
    if flag(0x10) {
        return Err(ObjError::invariant("MCD_DB_PARAMETER", "flag 1<<4 set"));
    }
    o.set("is_byte_pos_available", flag(0x20));
    if flag(0x40) {
        return Err(ObjError::invariant("MCD_DB_PARAMETER", "flag 1<<6 set"));
    }
    o.set("is_protocol_parameter", flag(0x80));
    if parameter_type == "eNRC_CONST" {
        return Err(ObjError::invariant("MCD_DB_PARAMETER", "is eNRC_CONST"));
    }
    Ok(o.into())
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

pub fn mcd_db_parameter_tablestruct(s: &mut DbStream) -> Result<Value> {
    let mut o = mcd_db_parameter(s)?.into_obj();
    o.set("key_param_short_name", s.ascii_string()?);
    o.set("table_ref", common::load_attributed_reference(s)?);
    Ok(o.into())
}

pub fn mcd_db_parameter_table_key(s: &mut DbStream) -> Result<Value> {
    let mut o = mcd_db_parameter(s)?.into_obj();
    let table = opt(s)?;
    let table_ref = table
        .is_null()
        .then(|| common::load_attributed_reference(s))
        .transpose()?;
    o.set("table", table);
    if let Some(table_ref) = table_ref {
        o.set("table_ref", table_ref);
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
    let env_data_desc = opt(s)?;
    if env_data_desc.is_null() {
        return Err(ObjError::invariant(
            "MCD_DB_PARAMETER_ENV_DATA_DESC",
            "db environment data not set",
        ));
    }
    o.set("env_data_desc", env_data_desc);
    o.set("byte_length", s.numeric(2, false)?);
    Ok(o.into())
}

pub fn mcd_db_table_parameter(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("key", s.unicode_string()?);
    o.set("audience_state", opt(s)?);
    o.set("disabled_additional_audiences", Value::Null);
    if s.u8()? != 0 {
        return Err(ObjError::invariant(
            "MCD_DB_TABLE_PARAMETER",
            "disabled_additional_audiences present",
        ));
    }
    o.set("enabled_additional_audiences", Value::Null);
    if s.u8()? != 0 {
        return Err(ObjError::invariant(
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
                return Err(ObjError::invariant(
                    "MCD_DB_TABLE_PARAMETER",
                    "unexpected named streams (A,B)",
                ));
            }
        }
        11 => {
            if s.read(8)? != A_ONLY {
                return Err(ObjError::invariant(
                    "MCD_DB_TABLE_PARAMETER",
                    "unexpected named stream (A)",
                ));
            }
        }
        n => {
            return Err(ObjError::invariant(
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
    expect_none(s, "MCD_DB_REQUEST", &["s3"], DbStream::ascii_string)?;
    o.set("request_parameters", opt(s)?);
    if s.u8()? != 0 {
        return Err(ObjError::invariant("MCD_DB_REQUEST", "SDGs present"));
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
    expect_none(s, "MCD_DB_RESPONSE", &["s3"], DbStream::ascii_string)?;
    o.set("response_parameters", opt(s)?);
    o.set("response_type", enums::mcd_response_type(s.u16()? as u32)?);
    if s.u8()? != 0 {
        return Err(ObjError::invariant("MCD_DB_RESPONSE", "SDGs present"));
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
    for (bit, key) in [
        (1, "disabled_additional_audiences"),
        (2, "enabled_additional_audiences"),
    ] {
        let audiences = (status & bit != 0)
            .then(|| common::load_named_reference_collection(s, default))
            .transpose()?;
        o.set(key, audiences);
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
    let items = s.list(2, |s| {
        Ok(obj! {
            "string": s.ascii_string()?,
            "service_protocol_parameters": opt(s)?,
        })
    })?;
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
    o.set(
        "service_protocol_parameters",
        s.list(2, DbStream::ascii_string)?,
    );
    Ok(o.into())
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
    expect_none(s, "MCD_DB_ENV_DATA_DESC", &["s1"], DbStream::unicode_string)?;
    let mut o = obj! {
        "long_name": s.unicode_string()?,
        "short_name": s.ascii_string()?,
    };
    expect_none(
        s,
        "MCD_DB_ENV_DATA_DESC",
        &["s4", "s5", "s6"],
        DbStream::ascii_string,
    )?;
    let map = s.list(2, |s| {
        Ok(obj! { "key": s.numeric(4, false)?, "string": s.ascii_string()? })
    })?;
    o.set("env_data_param_map", map);
    if s.u8()? != 0 {
        o.set("all_value_db_env_data_param", opt(s)?);
    }
    let params = s.list(2, |s| {
        Ok(obj! {
            "string": s.ascii_string()?,
            "param": opt(s)?,
            "vector": s.list(4, |s| s.numeric(4, false))?,
        })
    })?;
    o.set("env_data_params", params);
    Ok(o.into())
}

// ─────────────────────────────────── TABLE ───────────────────────────────────

pub fn mcd_db_table(s: &mut DbStream) -> Result<Value> {
    expect_none(s, "MCD_DB_TABLE", &["s1"], DbStream::ascii_string)?;
    let mut o = obj! {
        "some_id": s.ascii_string()?,
        "object_id": s.ascii_string()?,
        "description": s.unicode_string()?,
        "long_name": s.unicode_string()?,
        "short_name": s.ascii_string()?,
    };
    let map = s.list(4, |s| {
        Ok(obj! {
            "map_key": s.unicode_string()?,
            "reference": obj! {
                "object_id": s.ascii_string()?,
                "pool_id": s.ascii_string()?,
                "short_name": s.ascii_string()?,
            },
        })
    })?;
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
        return Err(ObjError::invariant("MCD_DB_TABLE", "SDGs present"));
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
    expect_none(s, "MCD_DB_UNIT", &["s6"], DbStream::ascii_string)?;
    o.set("display_name", s.unicode_string()?);
    o.set("factor_si_to_unit", s.f64()?);
    o.set("offset_si_to_unit", s.f64()?);
    o.set("physical_dimension", opt(s)?);
    let coll = RefKind::Reference {
        third_string: false,
    };
    let unit_group_refs = (s.u8()? != 0)
        .then(|| common::load_named_reference_collection(s, coll))
        .transpose()?;
    o.set("unit_group_refs", unit_group_refs);
    Ok(o.into())
}

pub fn mcd_db_unit_group(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("short_name", s.ascii_string()?);
    o.set("long_name", s.unicode_string()?);
    o.set("description", s.unicode_string()?);
    expect_none(
        s,
        "MCD_DB_UNIT_GROUP",
        &["s4", "s5", "s6"],
        DbStream::ascii_string,
    )?;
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
    expect_none(
        s,
        "MCD_DB_PHYSICAL_DIMENSION",
        &["s6"],
        DbStream::ascii_string,
    )?;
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
    expect_none(s, "MCD_DB_ECU", &["s4"], DbStream::ascii_string)?;
    o.set("long_name_id", s.ascii_string()?);
    o.set("description_id", s.ascii_string()?);
    let refs = s.list(2, |s| {
        Ok(obj! {
            "name": s.ascii_string()?,
            "reference": obj! {
                "object_id": s.ascii_string()?,
                "pool_id": s.ascii_string()?,
                "access_key": opt(s)?,
            },
        })
    })?;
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
    let patterns = s.list(2, |s| {
        Ok(obj! { "short_name": s.ascii_string()?, "items": opt(s)? })
    })?;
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
    three_nones(s, "MCD_DB_FUNCTIONAL_CLASS")?;
    let mut o = Object::new();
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
    let fcdp = s.list(2, |s| {
        Ok(obj! {
            "string": s.ascii_string()?,
            "map": common::load_string_to_reference_map(s, false, true, false)?,
        })
    })?;
    o.set("functional_class_data_primitive_refs_map", fcdp);
    for name in ["ecu_state_chart", "sub_component", "additional_audience"] {
        let m = common::load_string_to_reference_map(s, false, false, false)?;
        if !m.as_list().is_some_and(|l| l.is_empty()) {
            return Err(ObjError::invariant(
                "DB_LAYER_DATA",
                format!("{name}_ref_map not 0"),
            ));
        }
    }
    let env = s.list(2, |s| {
        Ok(obj! { "map_key": s.ascii_string()?, "env_data_desc": opt(s)? })
    })?;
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
    o.set("protocol_parameters", s.list(2, opt)?);
    s.u8()?; // padding, always zero in known data
    if s.u8()? != 0 {
        return Err(ObjError::invariant(
            "DB_LAYER_DATA",
            "special_data_group_refs not 0",
        ));
    }
    let m = common::load_string_to_reference_map(s, false, false, false)?;
    if !m.as_list().is_some_and(|l| l.is_empty()) {
        return Err(ObjError::invariant(
            "DB_LAYER_DATA",
            "db_diag_com_object_ref_map not 0",
        ));
    }
    Ok(o.into())
}

pub fn db_project_data(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("location_refs", s.list(2, mcd_db_location_references)?);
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
    o.set("ecu_variants", s.list(2, opt)?);
    Ok(o.into())
}

pub fn mcd_db_location_references(s: &mut DbStream) -> Result<Value> {
    Ok(obj! {
        "object_id": s.ascii_string()?,
        "pool_id": s.ascii_string()?,
        "access_keys": s.list(1, load_object)?,
    }
    .into())
}

pub fn mcd_db_logical_link(s: &mut DbStream) -> Result<Value> {
    fn string_to_object_map(s: &mut DbStream) -> Result<Vec<Value>> {
        s.list(2, |s| {
            Ok(obj! { "map_key": s.ascii_string()?, "object": opt(s)? })
        })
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
    // Count of logical-link refs; never populated in known data.
    let _logical_link_refs = s.numeric(2, false)?;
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
    let map = s.list(2, |s| {
        Ok(obj! {
            "string": s.ascii_string()?,
            "request_parameters_refs": s.list(2, |s| common::load_reference(s, false, false))?,
        })
    })?;
    Ok(obj! { "protocol_stack_map": map }.into())
}

pub fn db_vehicle_info_data(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set(
        "vehicle_information_refs",
        common::load_string_to_reference_map(s, false, false, false)?,
    );
    if s.numeric(2, false)? != 0 {
        return Err(ObjError::invariant("DB_VEHICLE_INFO_DATA", "counter not 0"));
    }
    Ok(o.into())
}

// ──────────────────────────── vehicle info / connectors ──────────────────────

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
    let ecu_base_variant = s.ascii_string()?;
    let ecu_base_variant_id = s.ascii_string()?;
    let ecu_variant = s.ascii_string()?;
    let ecu_variant_id = s.ascii_string()?;
    let functional_group = s.ascii_string()?;
    let multiple_ecu_job = s.ascii_string()?;
    let protocol = s.ascii_string()?;
    let location_type = enums::location_type(s.u16()? as u32)?;
    let var_id = s.ascii_string()?;
    // A pool id has the shape `d.d.d@<name>.<ext>`; anything else is a variant.
    let looks_like_pool = var_id.as_deref().is_some_and(|v| {
        let b = v.as_bytes();
        b.len() >= 8 && b[1] == b'.' && b[3] == b'.' && b[5] == b'@' && b[b.len() - 3] == b'.'
    });
    let mut key = String::new();
    for (field, value) in [
        ("Protocol", &protocol),
        ("FunctionalGroup", &functional_group),
        ("EcuBaseVariant", &ecu_base_variant),
        ("EcuVariant", &ecu_variant),
    ] {
        if let Some(v) = value {
            if !key.is_empty() {
                key.push('.');
            }
            write!(key, "[{field}]{v}").unwrap();
        }
    }
    let mut o = obj! {
        "ecu_base_variant": ecu_base_variant,
        "ecu_base_variant_id": ecu_base_variant_id,
        "ecu_variant": ecu_variant,
        "ecu_variant_id": ecu_variant_id,
        "functional_group": functional_group,
        "multiple_ecu_job": multiple_ecu_job,
        "protocol": protocol,
        "location_type": location_type,
    };
    if looks_like_pool {
        o.set("pool_id", var_id);
    } else {
        o.set("layer_data_object_id", var_id);
    }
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
    expect_none(
        s,
        "MCD_DB_SPECIAL_DATA_GROUP_CAPTION",
        &["s1", "s2", "s3"],
        DbStream::native_ascii_string,
    )?;
    let mut o = Object::new();
    o.set("description", s.native_unicode_string()?);
    o.set("long_name", s.native_unicode_string()?);
    o.set("short_name", s.native_ascii_string()?);
    Ok(o.into())
}
