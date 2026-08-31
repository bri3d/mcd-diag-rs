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

type Loader = fn(&mut DbStream) -> Result<Value>;

/// One row of the type catalog: wire tag, display name, parser.
struct ObjectType {
    tag: u16,
    name: &'static str,
    loader: Loader,
}

/// Every parseable MCD/ODX object type. **Sorted by `tag`** so the dispatcher
/// can binary-search it; if you add a row out of order the debug assertion in
/// [`lookup`] will fire on first use.
static OBJECT_TYPES: &[ObjectType] = &[
    ObjectType {
        tag: 0x0002,
        name: "DB_KEY_VECTOR",
        loader: loaders::db_key_vector,
    },
    ObjectType {
        tag: 0x0003,
        name: "DB_CASE",
        loader: loaders::db_case,
    },
    ObjectType {
        tag: 0x0004,
        name: "DB_CASES",
        loader: loaders::db_cases,
    },
    ObjectType {
        tag: 0x0005,
        name: "DB_COMPU_BASE",
        loader: loaders::db_compu_base,
    },
    ObjectType {
        tag: 0x000A,
        name: "DB_COMPU_METHOD",
        loader: loaders::db_compu_method,
    },
    ObjectType {
        tag: 0x0014,
        name: "DB_COMPU_RATIONAL_COEFFS",
        loader: loaders::db_compu_rational_coeffs,
    },
    ObjectType {
        tag: 0x0019,
        name: "DB_COMPU_SCALE",
        loader: loaders::db_compu_scale,
    },
    ObjectType {
        tag: 0x001E,
        name: "DB_COMPU_SCALES",
        loader: loaders::db_compu_scales,
    },
    ObjectType {
        tag: 0x0020,
        name: "DB_DEFAULT_CASE",
        loader: loaders::db_default_case,
    },
    ObjectType {
        tag: 0x0023,
        name: "DB_DIAG_CODED_TYPE",
        loader: loaders::db_diag_coded_type,
    },
    ObjectType {
        tag: 0x0028,
        name: "DB_DOP_DTC",
        loader: loaders::db_dop_dtc,
    },
    ObjectType {
        tag: 0x002C,
        name: "DB_DOP_SIMPLE_BASE",
        loader: loaders::db_dop_simple_base,
    },
    ObjectType {
        tag: 0x0031,
        name: "DB_LAYER_DATA",
        loader: loaders::db_layer_data,
    },
    ObjectType {
        tag: 0x0033,
        name: "DB_PROJECT_DATA",
        loader: loaders::db_project_data,
    },
    ObjectType {
        tag: 0x0034,
        name: "DB_VEHICLE_INFO_DATA",
        loader: loaders::db_vehicle_info_data,
    },
    ObjectType {
        tag: 0x0037,
        name: "DB_LIMIT",
        loader: loaders::db_limit,
    },
    ObjectType {
        tag: 0x003C,
        name: "DB_PHYSICAL_TYPE",
        loader: loaders::db_physical_type,
    },
    ObjectType {
        tag: 0x0041,
        name: "MCD_DB_CODE_INFORMATION",
        loader: loaders::mcd_db_code_information,
    },
    ObjectType {
        tag: 0x0042,
        name: "MCD_DB_CODE_INFORMATIONS",
        loader: loaders::mcd_db_code_informations,
    },
    ObjectType {
        tag: 0x004C,
        name: "DB_SWITCH_KEY",
        loader: loaders::db_switch_key,
    },
    ObjectType {
        tag: 0x004D,
        name: "MCD_ACCESS_KEY",
        loader: loaders::mcd_access_key,
    },
    ObjectType {
        tag: 0x0057,
        name: "MCD_DB_DIAG_TROUBLE_CODE",
        loader: loaders::mcd_db_diag_trouble_code,
    },
    ObjectType {
        tag: 0x005A,
        name: "MCD_DB_ECU_BASE_VARIANT",
        loader: loaders::mcd_db_ecu_base_variant,
    },
    ObjectType {
        tag: 0x005C,
        name: "MCD_DB_ECU_VARIANT",
        loader: loaders::mcd_db_ecu_variant,
    },
    ObjectType {
        tag: 0x005E,
        name: "MCD_DB_FUNCTIONAL_CLASS",
        loader: loaders::mcd_db_functional_class,
    },
    ObjectType {
        tag: 0x006A,
        name: "MCD_DB_LOGICAL_LINK",
        loader: loaders::mcd_db_logical_link,
    },
    ObjectType {
        tag: 0x006D,
        name: "MCD_DB_PARAMETERS",
        loader: loaders::mcd_db_parameters,
    },
    ObjectType {
        tag: 0x006E,
        name: "MCD_DB_PHYSICAL_VEHICLE_LINK_OR_INTERFACE",
        loader: loaders::mcd_db_physical_vehicle_link_or_interface,
    },
    ObjectType {
        tag: 0x0072,
        name: "MCD_DB_PROTOCOL_PARAMETER",
        loader: loaders::mcd_db_protocol_parameter,
    },
    ObjectType {
        tag: 0x0078,
        name: "MCD_DB_REQUEST",
        loader: loaders::mcd_db_request,
    },
    ObjectType {
        tag: 0x0079,
        name: "MCD_DB_REQUEST_PARAMETERS",
        loader: loaders::mcd_db_request_parameters,
    },
    ObjectType {
        tag: 0x0091,
        name: "MCD_DB_RESPONSE",
        loader: loaders::mcd_db_response,
    },
    ObjectType {
        tag: 0x0092,
        name: "MCD_DB_RESPONSE_PARAMETERS",
        loader: loaders::mcd_db_response_parameters,
    },
    ObjectType {
        tag: 0x0093,
        name: "MCD_DB_PARAMETER_DYNAMIC_ENDMARKER_FIELD",
        loader: loaders::mcd_db_parameter_dynamic_endmarker_field,
    },
    ObjectType {
        tag: 0x0094,
        name: "MCD_DB_PARAMETER_DYNAMIC_LENGTH_FIELD",
        loader: loaders::mcd_db_parameter_dynamic_length_field,
    },
    ObjectType {
        tag: 0x0095,
        name: "MCD_DB_PARAMETER_END_OF_PDU_FIELD",
        loader: loaders::mcd_db_parameter_end_of_pdu_field,
    },
    ObjectType {
        tag: 0x0096,
        name: "MCD_DB_PARAMETER_ENV_DATA_DESC",
        loader: loaders::mcd_db_parameter_env_data_desc,
    },
    ObjectType {
        tag: 0x0097,
        name: "MCD_DB_PARAMETER_ENV_DATA",
        loader: loaders::mcd_db_parameter_env_data,
    },
    ObjectType {
        tag: 0x00A0,
        name: "MCD_DB_PARAMETER_MULTIPLEXER",
        loader: loaders::mcd_db_parameter_multiplexer,
    },
    ObjectType {
        tag: 0x00A4,
        name: "MCD_DB_PARAMETER",
        loader: loaders::mcd_db_parameter,
    },
    ObjectType {
        tag: 0x00A5,
        name: "MCD_DB_PARAMETER_SIMPLE",
        loader: loaders::mcd_db_parameter_simple,
    },
    ObjectType {
        tag: 0x00A6,
        name: "MCD_DB_PARAMETER_STATIC_FIELD",
        loader: loaders::mcd_db_parameter_static_field,
    },
    ObjectType {
        tag: 0x00A7,
        name: "MCD_DB_MATCHING_REQUEST_PARAMETER",
        loader: loaders::mcd_db_matching_request_parameter,
    },
    ObjectType {
        tag: 0x00A8,
        name: "MCD_DB_PARAMETER_STRUCT_FIELD",
        loader: loaders::mcd_db_parameter_struct_field,
    },
    ObjectType {
        tag: 0x00AA,
        name: "MCD_DB_PARAMETER_STRUCTURE",
        loader: loaders::mcd_db_parameter_structure,
    },
    ObjectType {
        tag: 0x00AB,
        name: "MCD_DB_TABLE",
        loader: loaders::mcd_db_table,
    },
    ObjectType {
        tag: 0x00AC,
        name: "MCD_DB_TABLE_PARAMETER",
        loader: loaders::mcd_db_table_parameter,
    },
    ObjectType {
        tag: 0x00B0,
        name: "MCD_DB_PARAMETER_TABLESTRUCT",
        loader: loaders::mcd_db_parameter_tablestruct,
    },
    ObjectType {
        tag: 0x00B2,
        name: "MCD_DB_PARAMETER_TABLE_KEY",
        loader: loaders::mcd_db_parameter_table_key,
    },
    ObjectType {
        tag: 0x00BE,
        name: "MCD_DB_SERVICE",
        loader: loaders::mcd_db_service,
    },
    ObjectType {
        tag: 0x00BF,
        name: "MCD_DB_SINGLE_ECU_JOB",
        loader: loaders::mcd_db_single_ecu_job,
    },
    ObjectType {
        tag: 0x00C9,
        name: "MCD_DB_VEHICLE_CONNECTOR",
        loader: loaders::mcd_db_vehicle_connector,
    },
    ObjectType {
        tag: 0x00D0,
        name: "MCD_DB_VEHICLE_CONNECTORS",
        loader: loaders::mcd_db_vehicle_connectors,
    },
    ObjectType {
        tag: 0x00D1,
        name: "MCD_DB_VEHICLE_CONNECTOR_PIN",
        loader: loaders::mcd_db_vehicle_connector_pin,
    },
    ObjectType {
        tag: 0x00D2,
        name: "MCD_DB_VEHICLE_CONNECTOR_PINS",
        loader: loaders::mcd_db_vehicle_connector_pins,
    },
    ObjectType {
        tag: 0x00D4,
        name: "MCD_DB_VEHICLE_INFORMATION",
        loader: loaders::mcd_db_vehicle_information,
    },
    ObjectType {
        tag: 0x00F8,
        name: "MCD_DB_FLASH_JOB",
        loader: loaders::mcd_db_flash_job,
    },
    ObjectType {
        tag: 0x00FB,
        name: "MCD_INTERVAL",
        loader: loaders::mcd_interval,
    },
    ObjectType {
        tag: 0x00FD,
        name: "MCD_DB_FUNCTIONAL_GROUP",
        loader: loaders::mcd_db_functional_group,
    },
    ObjectType {
        tag: 0x0102,
        name: "MCD_DB_UNIT",
        loader: loaders::mcd_db_unit,
    },
    ObjectType {
        tag: 0x0104,
        name: "MCD_DB_UNIT_GROUP",
        loader: loaders::mcd_db_unit_group,
    },
    ObjectType {
        tag: 0x0107,
        name: "MCD_DB_STARTCOMMUNICATION",
        loader: loaders::mcd_db_startcommunication,
    },
    ObjectType {
        tag: 0x0108,
        name: "MCD_DB_STOPCOMMUNICATION",
        loader: loaders::mcd_db_stopcommunication,
    },
    ObjectType {
        tag: 0x010C,
        name: "MCD_DB_PHYSICAL_DIMENSION",
        loader: loaders::mcd_db_physical_dimension,
    },
    ObjectType {
        tag: 0x010D,
        name: "MCD_DB_ECU",
        loader: loaders::mcd_db_ecu,
    },
    ObjectType {
        tag: 0x0115,
        name: "MCD_AUDIENCE",
        loader: loaders::mcd_audience,
    },
    ObjectType {
        tag: 0x0195,
        name: "MCD_DB_MATCHING_PARAMETER",
        loader: loaders::mcd_db_matching_parameter,
    },
    ObjectType {
        tag: 0x0196,
        name: "MCD_DB_MATCHING_PARAMETERS",
        loader: loaders::mcd_db_matching_parameters,
    },
    ObjectType {
        tag: 0x019A,
        name: "MCD_DB_MATCHING_PATTERN",
        loader: loaders::mcd_db_matching_pattern,
    },
    ObjectType {
        tag: 0x019B,
        name: "MCD_DB_MATCHING_PATTERNS",
        loader: loaders::mcd_db_matching_patterns,
    },
    ObjectType {
        tag: 0x0201,
        name: "MCD_SCALE_CONSTRAINTS",
        loader: loaders::mcd_scale_constraints,
    },
    ObjectType {
        tag: 0x0202,
        name: "MCD_SCALE_CONSTRAINT",
        loader: loaders::mcd_scale_constraint,
    },
    ObjectType {
        tag: 0x0203,
        name: "MCD_CONSTRAINT",
        loader: loaders::mcd_constraint,
    },
    ObjectType {
        tag: 0x0210,
        name: "MCD_DB_SPECIAL_DATA_GROUP_CAPTION",
        loader: loaders::mcd_db_special_data_group_caption,
    },
    ObjectType {
        tag: 0x0309,
        name: "MCD_DB_ENV_DATA_DESC",
        loader: loaders::mcd_db_env_data_desc,
    },
    ObjectType {
        tag: 0x0319,
        name: "DB_COM_PARAM_SPEC",
        loader: loaders::db_com_param_spec,
    },
];

fn lookup(tag: u16) -> Option<&'static ObjectType> {
    debug_assert!(
        OBJECT_TYPES.windows(2).all(|w| w[0].tag < w[1].tag),
        "OBJECT_TYPES must be sorted strictly ascending by tag",
    );
    OBJECT_TYPES
        .binary_search_by_key(&tag, |t| t.tag)
        .ok()
        .map(|i| &OBJECT_TYPES[i])
}

/// The display name for a wire tag, or `None` if the tag isn't parseable.
pub fn object_type_name(tag: u16) -> Option<&'static str> {
    lookup(tag).map(|t| t.name)
}

/// Parse one type-tagged object from the stream: read the `u16` tag, look up
/// its loader, and stamp `#OBJECT_TYPE` onto an object result.
pub fn load_object_from_stream(s: &mut DbStream) -> Result<Value> {
    let tag = s.u16()?;
    let entry = lookup(tag).ok_or(ObjError::UnknownTag(tag))?;
    let value = (entry.loader)(s)?;
    Ok(match value {
        Value::Obj(mut o) => {
            o.prepend("#OBJECT_TYPE", entry.name);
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
/// leaves exactly the 3-byte trailer unconsumed.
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
