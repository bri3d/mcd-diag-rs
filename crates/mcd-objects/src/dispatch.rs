//! MCD/ODX object-type catalog and dispatch.
//!
//! [`OBJECT_TYPES`] is the single source of truth — each row binds an
//! on-wire tag to its display name and the loader that parses it. Lookup is
//! a binary search keyed on `tag`; [`object_type_name`] and dispatch both
//! go through it. Adding a new type means one new row here plus a `loaders.rs`
//! entry.

use mcd_strings::StringStorage;

use crate::error::{ObjError, Result};
use crate::loaders;
use crate::stream::DbStream;
use crate::value::Value;

pub(crate) type Loader = fn(&mut DbStream) -> Result<Value>;

/// One row of the type catalog: wire tag, display name, parser.
type ObjectType = (u16, &'static str, Loader);

/// Every parseable MCD/ODX object type. **Sorted by tag** so the dispatcher
/// can binary-search it; `object_types_sorted` in the tests checks the order.
static OBJECT_TYPES: &[ObjectType] = &[
    (0x0002, "DB_KEY_VECTOR", loaders::db_key_vector),
    (0x0003, "DB_CASE", loaders::db_case),
    (0x0004, "DB_CASES", loaders::collection_u32),
    (0x0005, "DB_COMPU_BASE", loaders::db_compu_base),
    (0x000A, "DB_COMPU_METHOD", loaders::db_compu_method),
    (
        0x0014,
        "DB_COMPU_RATIONAL_COEFFS",
        loaders::db_compu_rational_coeffs,
    ),
    (0x0019, "DB_COMPU_SCALE", loaders::db_compu_scale),
    (0x001E, "DB_COMPU_SCALES", loaders::collection_u32),
    (0x0020, "DB_DEFAULT_CASE", loaders::db_case_base),
    (0x0023, "DB_DIAG_CODED_TYPE", loaders::db_diag_coded_type),
    (0x0028, "DB_DOP_DTC", loaders::db_dop_dtc),
    (0x002C, "DB_DOP_SIMPLE_BASE", loaders::db_dop_simple_base),
    (0x0031, "DB_LAYER_DATA", loaders::db_layer_data),
    (0x0033, "DB_PROJECT_DATA", loaders::db_project_data),
    (
        0x0034,
        "DB_VEHICLE_INFO_DATA",
        loaders::db_vehicle_info_data,
    ),
    (0x0037, "DB_LIMIT", loaders::db_limit),
    (0x003C, "DB_PHYSICAL_TYPE", loaders::db_physical_type),
    (
        0x0041,
        "MCD_DB_CODE_INFORMATION",
        loaders::mcd_db_code_information,
    ),
    (0x0042, "MCD_DB_CODE_INFORMATIONS", loaders::collection_u32),
    (0x004C, "DB_SWITCH_KEY", loaders::db_switch_key),
    (0x004D, "MCD_ACCESS_KEY", loaders::mcd_access_key),
    (
        0x0057,
        "MCD_DB_DIAG_TROUBLE_CODE",
        loaders::mcd_db_diag_trouble_code,
    ),
    (
        0x005A,
        "MCD_DB_ECU_BASE_VARIANT",
        loaders::mcd_db_ecu_base_variant,
    ),
    (0x005C, "MCD_DB_ECU_VARIANT", loaders::mcd_db_ecu_variant),
    (
        0x005E,
        "MCD_DB_FUNCTIONAL_CLASS",
        loaders::mcd_db_functional_class,
    ),
    (0x006A, "MCD_DB_LOGICAL_LINK", loaders::mcd_db_logical_link),
    (0x006D, "MCD_DB_PARAMETERS", loaders::collection_u16),
    (
        0x006E,
        "MCD_DB_PHYSICAL_VEHICLE_LINK_OR_INTERFACE",
        loaders::mcd_db_physical_vehicle_link_or_interface,
    ),
    (
        0x0072,
        "MCD_DB_PROTOCOL_PARAMETER",
        loaders::mcd_db_protocol_parameter,
    ),
    (0x0078, "MCD_DB_REQUEST", loaders::mcd_db_request),
    (0x0079, "MCD_DB_REQUEST_PARAMETERS", loaders::collection_u16),
    (0x0091, "MCD_DB_RESPONSE", loaders::mcd_db_response),
    (
        0x0092,
        "MCD_DB_RESPONSE_PARAMETERS",
        loaders::collection_u16,
    ),
    (
        0x0093,
        "MCD_DB_PARAMETER_DYNAMIC_ENDMARKER_FIELD",
        loaders::mcd_db_parameter_dynamic_endmarker_field,
    ),
    (
        0x0094,
        "MCD_DB_PARAMETER_DYNAMIC_LENGTH_FIELD",
        loaders::mcd_db_parameter_dynamic_length_field,
    ),
    (
        0x0095,
        "MCD_DB_PARAMETER_END_OF_PDU_FIELD",
        loaders::mcd_db_parameter_end_of_pdu_field,
    ),
    (
        0x0096,
        "MCD_DB_PARAMETER_ENV_DATA_DESC",
        loaders::mcd_db_parameter_env_data_desc,
    ),
    (
        0x0097,
        "MCD_DB_PARAMETER_ENV_DATA",
        loaders::mcd_db_parameter_env_data,
    ),
    (
        0x00A0,
        "MCD_DB_PARAMETER_MULTIPLEXER",
        loaders::mcd_db_parameter_multiplexer,
    ),
    (0x00A4, "MCD_DB_PARAMETER", loaders::mcd_db_parameter),
    (0x00A5, "MCD_DB_PARAMETER_SIMPLE", loaders::mcd_db_parameter),
    (
        0x00A6,
        "MCD_DB_PARAMETER_STATIC_FIELD",
        loaders::mcd_db_parameter_static_field,
    ),
    (
        0x00A7,
        "MCD_DB_MATCHING_REQUEST_PARAMETER",
        loaders::mcd_db_matching_request_parameter,
    ),
    (
        0x00A8,
        "MCD_DB_PARAMETER_STRUCT_FIELD",
        loaders::mcd_db_protocol_parameter,
    ),
    (
        0x00AA,
        "MCD_DB_PARAMETER_STRUCTURE",
        loaders::mcd_db_parameter_structure,
    ),
    (0x00AB, "MCD_DB_TABLE", loaders::mcd_db_table),
    (
        0x00AC,
        "MCD_DB_TABLE_PARAMETER",
        loaders::mcd_db_table_parameter,
    ),
    (
        0x00B0,
        "MCD_DB_PARAMETER_TABLESTRUCT",
        loaders::mcd_db_parameter_tablestruct,
    ),
    (
        0x00B2,
        "MCD_DB_PARAMETER_TABLE_KEY",
        loaders::mcd_db_parameter_table_key,
    ),
    (0x00BE, "MCD_DB_SERVICE", loaders::mcd_db_service),
    (0x00BF, "MCD_DB_SINGLE_ECU_JOB", loaders::mcd_db_job),
    (
        0x00C9,
        "MCD_DB_VEHICLE_CONNECTOR",
        loaders::mcd_db_vehicle_connector,
    ),
    (0x00D0, "MCD_DB_VEHICLE_CONNECTORS", loaders::collection_u16),
    (
        0x00D1,
        "MCD_DB_VEHICLE_CONNECTOR_PIN",
        loaders::mcd_db_vehicle_connector_pin,
    ),
    (
        0x00D2,
        "MCD_DB_VEHICLE_CONNECTOR_PINS",
        loaders::collection_u16,
    ),
    (
        0x00D4,
        "MCD_DB_VEHICLE_INFORMATION",
        loaders::mcd_db_vehicle_information,
    ),
    (0x00F8, "MCD_DB_FLASH_JOB", loaders::mcd_db_job),
    (0x00FB, "MCD_INTERVAL", loaders::mcd_interval),
    (
        0x00FD,
        "MCD_DB_FUNCTIONAL_GROUP",
        loaders::mcd_db_functional_group,
    ),
    (0x0102, "MCD_DB_UNIT", loaders::mcd_db_unit),
    (0x0104, "MCD_DB_UNIT_GROUP", loaders::mcd_db_unit_group),
    (
        0x0107,
        "MCD_DB_STARTCOMMUNICATION",
        loaders::mcd_db_startcommunication,
    ),
    (
        0x0108,
        "MCD_DB_STOPCOMMUNICATION",
        loaders::mcd_db_startcommunication,
    ),
    (
        0x010C,
        "MCD_DB_PHYSICAL_DIMENSION",
        loaders::mcd_db_physical_dimension,
    ),
    (0x010D, "MCD_DB_ECU", loaders::mcd_db_ecu),
    (0x0115, "MCD_AUDIENCE", loaders::mcd_audience),
    (
        0x0195,
        "MCD_DB_MATCHING_PARAMETER",
        loaders::mcd_db_matching_parameter,
    ),
    (
        0x0196,
        "MCD_DB_MATCHING_PARAMETERS",
        loaders::collection_u32,
    ),
    (
        0x019A,
        "MCD_DB_MATCHING_PATTERN",
        loaders::mcd_db_matching_pattern,
    ),
    (0x019B, "MCD_DB_MATCHING_PATTERNS", loaders::collection_u32),
    (0x0201, "MCD_SCALE_CONSTRAINTS", loaders::collection_u32),
    (
        0x0202,
        "MCD_SCALE_CONSTRAINT",
        loaders::mcd_scale_constraint,
    ),
    (0x0203, "MCD_CONSTRAINT", loaders::mcd_constraint),
    (
        0x0210,
        "MCD_DB_SPECIAL_DATA_GROUP_CAPTION",
        loaders::mcd_db_special_data_group_caption,
    ),
    (
        0x0309,
        "MCD_DB_ENV_DATA_DESC",
        loaders::mcd_db_env_data_desc,
    ),
    (0x0319, "DB_COM_PARAM_SPEC", loaders::db_com_param_spec),
];

fn lookup(tag: u16) -> Option<&'static ObjectType> {
    OBJECT_TYPES
        .binary_search_by_key(&tag, |t| t.0)
        .ok()
        .map(|i| &OBJECT_TYPES[i])
}

/// The display name for a wire tag, or `None` if the tag isn't parseable.
pub fn object_type_name(tag: u16) -> Option<&'static str> {
    lookup(tag).map(|t| t.1)
}

/// Parse one type-tagged object from the stream: read the `u16` tag, look up
/// its loader, and stamp `#OBJECT_TYPE` onto an object result.
pub fn load_object_from_stream(s: &mut DbStream) -> Result<Value> {
    let tag = s.u16()?;
    let (_, name, loader) = *lookup(tag).ok_or(ObjError::UnknownTag(tag))?;
    let value = loader(s)?;
    Ok(match value {
        Value::Obj(mut o) => {
            o.prepend("#OBJECT_TYPE", name);
            Value::Obj(o)
        }
        other => other,
    })
}

/// Parse an optional nested object: a `0|1` flag, then the object if present.
pub fn load_object_if_exists(s: &mut DbStream) -> Result<Value> {
    match s.u8()? {
        0 => Ok(Value::Null),
        1 => load_object_from_stream(s),
        n => Err(ObjError::BadExistsFlag(n)),
    }
}

/// Parse a complete decompressed `.db` object. A correctly-parsed object
/// leaves exactly the 3-byte `#>\0` sentinel unconsumed (`#<\0` for
/// `MCD_DB_TABLE_PARAMETER`, which ends in named-stream framing).
pub fn load_object(data: &[u8], strings: &StringStorage) -> Result<Value> {
    let mut s = DbStream::new(data, strings);
    let value = load_object_from_stream(&mut s)?;
    let remaining = s.remaining();
    if remaining != 3 {
        let object = value.object_type().unwrap_or("<collection>").to_string();
        return Err(ObjError::Trailing { object, remaining });
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::OBJECT_TYPES;

    #[test]
    fn object_types_sorted() {
        assert!(
            OBJECT_TYPES.windows(2).all(|w| w[0].0 < w[1].0),
            "OBJECT_TYPES must be sorted strictly ascending by tag"
        );
    }
}
