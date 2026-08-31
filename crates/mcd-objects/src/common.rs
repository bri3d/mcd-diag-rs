//! Shared inline sub-structure loaders.
//! These are not type-tagged objects — they are read inline by many loaders.

use crate::enums;
use crate::error::Result;
use crate::stream::DbStream;
use crate::value::{Object, Value};

/// Which reference loader a named-reference collection uses for its entries.
#[derive(Clone, Copy)]
pub enum RefKind {
    /// `load_reference(stream, third_string, string_vector=false)`
    Reference { third_string: bool },
    /// `load_DbDiagComObjectReference`
    DiagCom,
    /// `loadDbAttributedObjectReference`
    Attributed,
}

/// `load_reference` — a `DbObjectReference`.
pub fn load_reference(s: &mut DbStream, third_string: bool, string_vector: bool) -> Result<Value> {
    let mut o = Object::new();
    o.set("object_id", s.ascii_string()?);
    o.set("pool_id", s.ascii_string()?);
    if third_string {
        o.set("object_id2", s.ascii_string()?);
    }
    if string_vector {
        let count = s.u8()?;
        let mut strings = Vec::new();
        for _ in 0..count {
            strings.push(Value::from(s.ascii_string()?));
        }
        o.set("strings", strings);
    }
    Ok(o.into())
}

/// `loadDbAttributedObjectReference` — reference plus a `u8`-counted string vec.
pub fn load_attributed_reference(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("object_id", s.ascii_string()?);
    o.set("pool_id", s.ascii_string()?);
    let count = s.u8()?;
    let mut strings = Vec::new();
    for _ in 0..count {
        strings.push(Value::from(s.ascii_string()?));
    }
    o.set("strings", strings);
    Ok(o.into())
}

/// `load_DbDiagComObjectReference`.
pub fn load_diag_com_reference(s: &mut DbStream) -> Result<Value> {
    let mut o = Object::new();
    o.set("attrib_obj_ref", load_attributed_reference(s)?);
    o.set("number", s.numeric(1, false)?);
    let mot = s.u16()?;
    o.set("mcd_object_type", enums::mcd_object_type(mot as u32)?);
    if s.u8()? != 0 {
        o.set("strings", load_ascii_string_vector(s)?);
    }
    Ok(o.into())
}

fn load_one_reference(s: &mut DbStream, kind: RefKind) -> Result<Value> {
    match kind {
        RefKind::Reference { third_string } => load_reference(s, third_string, false),
        RefKind::DiagCom => load_diag_com_reference(s),
        RefKind::Attributed => load_attributed_reference(s),
    }
}

/// `loadNamedObjectReferenceFromObjectStream`.
pub fn load_named_reference(s: &mut DbStream, kind: RefKind) -> Result<Value> {
    let mut o = Object::new();
    o.set("name", s.ascii_string()?);
    o.set("reference", load_one_reference(s, kind)?);
    Ok(o.into())
}

/// `loadNamedObjectReferenceCollectionFromObjectStream` — a `u16`-counted list.
pub fn load_named_reference_collection(s: &mut DbStream, kind: RefKind) -> Result<Value> {
    let count = s.numeric(2, false)?;
    let mut list = Vec::new();
    for _ in 0..count {
        list.push(load_named_reference(s, kind)?);
    }
    Ok(Value::List(list))
}

/// `loadAsciiStringVectorFromObjectStream` — a `u16`-counted ASCII string list.
pub fn load_ascii_string_vector(s: &mut DbStream) -> Result<Value> {
    let count = s.numeric(2, false)?;
    let mut list = Vec::new();
    for _ in 0..count {
        list.push(Value::from(s.ascii_string()?));
    }
    Ok(Value::List(list))
}

/// `loadStringVectorMapFromObjectStream` — `u16`-counted `{map_key, strings}`.
pub fn load_string_vector_map(s: &mut DbStream) -> Result<Value> {
    let count = s.numeric(2, false)?;
    let mut list = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("map_key", s.ascii_string()?);
        item.set("strings", load_ascii_string_vector(s)?);
        list.push(item.into());
    }
    Ok(Value::List(list))
}

/// `loadStringToReferenceMap` — `u16`-counted `{map_key, reference}`.
pub fn load_string_to_reference_map(
    s: &mut DbStream,
    string_vector_in_reference: bool,
    is_diag_com: bool,
    is_named: bool,
) -> Result<Value> {
    let count = s.numeric(2, false)?;
    let mut list = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("map_key", s.ascii_string()?);
        let reference = if is_diag_com {
            load_diag_com_reference(s)?
        } else if is_named {
            load_named_reference(
                s,
                RefKind::Reference {
                    third_string: false,
                },
            )?
        } else {
            load_reference(s, false, string_vector_in_reference)?
        };
        item.set("reference", reference);
        list.push(item.into());
    }
    Ok(Value::List(list))
}

/// `loadMCDValueFromObjectStream` — a tagged value, or `Null` for `eNO_TYPE`.
pub fn load_mcd_value(s: &mut DbStream) -> Result<Value> {
    let data_type = enums::mcd_value_data_type(s.numeric(1, false)? as u32)?;
    if data_type == "eNO_TYPE" {
        return Ok(Value::Null);
    }
    let mut o = Object::new();
    o.set("data_type", data_type);
    let value = match data_type {
        "eA_ASCIISTRING" => Value::from(s.ascii_string()?),
        "eA_UNICODE2STRING" => Value::from(s.unicode_string()?),
        "eA_FLOAT32" => Value::Float(s.f32()? as f64),
        "eA_FLOAT64" => Value::Float(s.f64()?),
        "eA_INT32" => Value::Int(s.numeric(4, true)?),
        "eA_UINT32" => Value::Int(s.numeric(4, false)?),
        "eA_BITFIELD" | "eA_BYTEFIELD" => {
            let mut bytes = Vec::new();
            if s.u8()? != 0 {
                let size = s.numeric(2, false)? as usize;
                bytes = s.read(size)?.to_vec();
            }
            Value::Bytes(bytes)
        }
        other => {
            return Err(crate::error::ObjError::assert(
                "MCDValue",
                format!("unknown how to retrieve MCD value with type {other}"),
            ))
        }
    };
    o.set("value", value);
    Ok(o.into())
}

/// `loadBytefieldFromObjectStream` — an optional `u32`-counted byte blob.
pub fn load_bytefield(s: &mut DbStream) -> Result<Value> {
    let mut bytes = Vec::new();
    if s.u8()? != 0 {
        let size = s.numeric(4, false)? as usize;
        bytes = s.read(size)?.to_vec();
    }
    Ok(Value::Bytes(bytes))
}

/// `loadObjectReferenceCollectionFromObjectStream_MCDDbSpecialDataGroupImplRef`.
pub fn load_sdg_reference_collection(s: &mut DbStream) -> Result<Value> {
    let count = s.numeric(2, false)?;
    let mut list = Vec::new();
    for _ in 0..count {
        let mut item = Object::new();
        item.set("object_id", s.numeric(4, false)?);
        list.push(item.into());
    }
    Ok(Value::List(list))
}
