//! Shared inline sub-structure loaders.
//! These are not type-tagged objects — they are read inline by many loaders.

use crate::enums;
use crate::error::Result;
use crate::stream::DbStream;
use crate::value::{obj, Value};

/// Which reference loader a named-reference collection uses for its entries.
#[derive(Clone, Copy)]
pub enum RefKind {
    /// A `DbObjectReference`, optionally with a third string.
    Reference { third_string: bool },
    /// A `DbDiagComObjectReference`.
    DiagCom,
    /// A `DbAttributedObjectReference`.
    Attributed,
}

/// `load_reference` — a `DbObjectReference`.
pub fn load_reference(s: &mut DbStream, third_string: bool, string_vector: bool) -> Result<Value> {
    let mut o = obj! {
        "object_id": s.ascii_string()?,
        "pool_id": s.ascii_string()?,
    };
    if third_string {
        o.set("object_id2", s.ascii_string()?);
    }
    if string_vector {
        o.set("strings", s.list(1, DbStream::ascii_string)?);
    }
    Ok(o.into())
}

/// `loadDbAttributedObjectReference` — reference plus a `u8`-counted string vec.
pub fn load_attributed_reference(s: &mut DbStream) -> Result<Value> {
    Ok(obj! {
        "object_id": s.ascii_string()?,
        "pool_id": s.ascii_string()?,
        "strings": s.list(1, DbStream::ascii_string)?,
    }
    .into())
}

/// `load_DbDiagComObjectReference`.
pub fn load_diag_com_reference(s: &mut DbStream) -> Result<Value> {
    let mut o = obj! {
        "attrib_obj_ref": load_attributed_reference(s)?,
        "number": s.numeric(1, false)?,
        "mcd_object_type": enums::mcd_object_type(s.u16()? as u32)?,
    };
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
    Ok(obj! {
        "name": s.ascii_string()?,
        "reference": load_one_reference(s, kind)?,
    }
    .into())
}

/// `loadNamedObjectReferenceCollectionFromObjectStream` — a `u16`-counted list.
pub fn load_named_reference_collection(s: &mut DbStream, kind: RefKind) -> Result<Value> {
    Ok(s.list(2, |s| load_named_reference(s, kind))?.into())
}

/// `loadAsciiStringVectorFromObjectStream` — a `u16`-counted ASCII string list.
pub fn load_ascii_string_vector(s: &mut DbStream) -> Result<Value> {
    Ok(s.list(2, DbStream::ascii_string)?.into())
}

/// `loadStringVectorMapFromObjectStream` — `u16`-counted `{map_key, strings}`.
pub fn load_string_vector_map(s: &mut DbStream) -> Result<Value> {
    Ok(s.list(2, |s| {
        Ok(obj! {
            "map_key": s.ascii_string()?,
            "strings": load_ascii_string_vector(s)?,
        })
    })?
    .into())
}

/// `loadStringToReferenceMap` — `u16`-counted `{map_key, reference}`.
pub fn load_string_to_reference_map(
    s: &mut DbStream,
    string_vector_in_reference: bool,
    is_diag_com: bool,
    is_named: bool,
) -> Result<Value> {
    let reference = |s: &mut DbStream| {
        if is_diag_com {
            load_diag_com_reference(s)
        } else if is_named {
            load_named_reference(
                s,
                RefKind::Reference {
                    third_string: false,
                },
            )
        } else {
            load_reference(s, false, string_vector_in_reference)
        }
    };
    Ok(s.list(2, |s| {
        Ok(obj! {
            "map_key": s.ascii_string()?,
            "reference": reference(s)?,
        })
    })?
    .into())
}

/// `loadMCDValueFromObjectStream` — a tagged value, or `Null` for `eNO_TYPE`.
pub fn load_mcd_value(s: &mut DbStream) -> Result<Value> {
    let data_type = enums::mcd_value_data_type(s.numeric(1, false)? as u32)?;
    if data_type == "eNO_TYPE" {
        return Ok(Value::Null);
    }
    let value = match data_type {
        "eA_ASCIISTRING" => Value::from(s.ascii_string()?),
        "eA_UNICODE2STRING" => Value::from(s.unicode_string()?),
        "eA_FLOAT32" => Value::Float(s.f32()? as f64),
        "eA_FLOAT64" => Value::Float(s.f64()?),
        "eA_INT32" => Value::Int(s.numeric(4, true)?),
        "eA_UINT32" => Value::Int(s.numeric(4, false)?),
        "eA_BITFIELD" | "eA_BYTEFIELD" => Value::Bytes(counted_bytes(s, 2)?),
        other => {
            return Err(crate::error::ObjError::invariant(
                "MCDValue",
                format!("unknown how to retrieve MCD value with type {other}"),
            ))
        }
    };
    Ok(obj! { "data_type": data_type, "value": value }.into())
}

/// `loadBytefieldFromObjectStream` — an optional `u32`-counted byte blob.
pub fn load_bytefield(s: &mut DbStream) -> Result<Value> {
    Ok(Value::Bytes(counted_bytes(s, 4)?))
}

/// A presence flag, then a `width`-byte count and that many bytes; empty when
/// the flag is clear.
fn counted_bytes(s: &mut DbStream, width: usize) -> Result<Vec<u8>> {
    if s.u8()? == 0 {
        return Ok(Vec::new());
    }
    let size = s.numeric(width, false)? as usize;
    Ok(s.read(size)?.to_vec())
}

/// `loadObjectReferenceCollectionFromObjectStream_MCDDbSpecialDataGroupImplRef`.
pub fn load_sdg_reference_collection(s: &mut DbStream) -> Result<Value> {
    Ok(
        s.list(2, |s| Ok(obj! { "object_id": s.numeric(4, false)? }))?
            .into(),
    )
}
