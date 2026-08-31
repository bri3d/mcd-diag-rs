//! Encoding a UDS request from an MCD service definition.
//!
//! The service's parameter list gives the layout: byte and bit positions,
//! widths, and the constants. The caller supplies only the values the database
//! leaves open, by parameter short name. Nothing about the request — service
//! id, sub-function, routine identifier, field order — is stated here.
//!
//! A `PARAM-LENGTH-INFO-TYPE` parameter takes its width from a sibling
//! `LENGTH-KEY`, named by [`mcd_schema::LeafDop::length_key_short_name`]. When
//! the caller sets such a parameter and leaves its key unset, the key is
//! filled from the value's encoded length.

use std::collections::HashMap;

use mcd_schema::{DiagService, Dop, LeafDop, Parameter};

use crate::error::FlashError;

type Result<T> = std::result::Result<T, FlashError>;

/// A value for one request parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldValue {
    /// Packed big-endian into the parameter's bit width.
    Int(u64),
    /// Used verbatim; the parameter must be byte-aligned and whole bytes.
    Bytes(Vec<u8>),
    /// A TEXTTABLE option named by its label, resolved through the
    /// parameter's compu scales — the form the database states these values
    /// in (`"Off"`, `"enableRxAndDisableTx"`), and the only one stable across
    /// ECUs, whose coded values differ.
    Label(String),
}

impl From<u64> for FieldValue {
    fn from(v: u64) -> Self {
        Self::Int(v)
    }
}

impl From<u8> for FieldValue {
    fn from(v: u8) -> Self {
        Self::Int(v as u64)
    }
}

impl From<Vec<u8>> for FieldValue {
    fn from(v: Vec<u8>) -> Self {
        Self::Bytes(v)
    }
}

impl From<&str> for FieldValue {
    fn from(v: &str) -> Self {
        Self::Label(v.to_owned())
    }
}

/// Builds one request from a service definition plus caller-supplied values.
#[derive(Debug, Clone)]
pub struct RequestBuilder<'a> {
    service: &'a DiagService,
    values: HashMap<String, FieldValue>,
}

impl<'a> RequestBuilder<'a> {
    pub fn new(service: &'a DiagService) -> Self {
        Self {
            service,
            values: HashMap::new(),
        }
    }

    /// Supplies one parameter by MCD short name (`Param_MemorAddre`, …).
    pub fn set(mut self, short_name: &str, value: impl Into<FieldValue>) -> Self {
        self.values.insert(short_name.to_owned(), value.into());
        self
    }

    /// Encodes the request.
    pub fn build(&self) -> Result<Vec<u8>> {
        let request =
            self.service
                .request
                .as_ref()
                .ok_or_else(|| FlashError::ServiceNotEncodable {
                    service: self.service.short_name.clone(),
                    why: "has no request structure",
                })?;

        let mut values = self.values.clone();
        fill_length_keys(&request.parameters, &mut values);

        let mut buf: Vec<u8> = Vec::new();
        // Parameters past the first variable-length one carry no byte
        // position and follow in declaration order.
        let mut cursor = 0usize;
        for param in &request.parameters {
            let name = param.short_name.clone().unwrap_or_default();
            let leaf = leaf_of(param);
            let at = param.byte_position.map(|p| p as usize).unwrap_or(cursor);

            let bytes = match self.encoded(param, leaf, &values, &name)? {
                Some(b) => b,
                None => continue,
            };

            let bit_position = param.bit_position;
            let bit_length = leaf.and_then(|l| l.bit_length);
            match bit_length {
                // Sub-byte field: OR into place so the parameters sharing a
                // byte (sub-function and its suppress-response bit, the two
                // ALFID nibbles) combine.
                Some(bits) if bits % 8 != 0 || bit_position % 8 != 0 => {
                    let value = be_to_u64(&bytes);
                    if bits > 64 {
                        return Err(self.not_encodable(&name, "sub-byte field wider than 64 bits"));
                    }
                    let mask = if bits == 64 {
                        u64::MAX
                    } else {
                        (1u64 << bits) - 1
                    };
                    let shifted = (value & mask) << bit_position;
                    let width = ((bits + bit_position).div_ceil(8)) as usize;
                    grow(&mut buf, at + width);
                    for i in 0..width {
                        let byte = (shifted >> (8 * (width - 1 - i))) as u8;
                        buf[at + i] |= byte;
                    }
                    cursor = cursor.max(at + width);
                }
                _ => {
                    grow(&mut buf, at + bytes.len());
                    buf[at..at + bytes.len()].copy_from_slice(&bytes);
                    cursor = cursor.max(at + bytes.len());
                }
            }
        }
        Ok(buf)
    }

    /// This parameter's bytes, or `None` when it contributes nothing.
    fn encoded(
        &self,
        param: &Parameter,
        leaf: Option<&LeafDop>,
        values: &HashMap<String, FieldValue>,
        name: &str,
    ) -> Result<Option<Vec<u8>>> {
        let kind = param.parameter_type.as_deref().unwrap_or("");
        let width = leaf
            .and_then(|l| l.bit_length)
            .map(|b| b.div_ceil(8) as usize);

        // A supplied value always wins, whatever the parameter type.
        if let Some(value) = values.get(name) {
            return Ok(Some(match value {
                FieldValue::Bytes(b) => b.clone(),
                FieldValue::Int(v) => {
                    let width = width.ok_or_else(|| {
                        self.not_encodable(name, "integer given for a variable-length parameter")
                    })?;
                    to_be(*v, width)
                }
                FieldValue::Label(label) => {
                    let width = width.ok_or_else(|| {
                        self.not_encodable(name, "label given for a variable-length parameter")
                    })?;
                    let coded = coded_value(leaf, &serde_json::Value::String(label.clone()))
                        .ok_or_else(|| self.not_encodable(name, "no such TEXTTABLE option"))?;
                    to_be(coded, width)
                }
            }));
        }

        match kind {
            "CODED-CONST" | "PHYS-CONST" | "VALUE" | "RESERVED" => {}
            other => {
                return Err(self.not_encodable(
                    name,
                    match other {
                        "LENGTH-KEY" => "length key has no value and keys nothing supplied",
                        _ => "unsupported parameter type",
                    },
                ))
            }
        }

        let width = width.ok_or_else(|| self.not_encodable(name, "no value supplied"))?;
        if kind == "RESERVED" {
            return Ok(Some(vec![0u8; width]));
        }

        let literal = param
            .constant
            .as_ref()
            .or(param.default_value.as_ref())
            .ok_or_else(|| self.not_encodable(name, "no value supplied and no constant"))?
            .get("value")
            .ok_or_else(|| self.not_encodable(name, "constant has no value"))?;

        let coded = coded_value(leaf, literal)
            .ok_or_else(|| self.not_encodable(name, "constant does not resolve to a number"))?;
        Ok(Some(to_be(coded, width)))
    }

    fn not_encodable(&self, param: &str, why: &'static str) -> FlashError {
        FlashError::ParameterNotEncodable {
            service: self.service.short_name.clone(),
            parameter: param.to_owned(),
            why,
        }
    }
}

/// Sets each unset `LENGTH-KEY` from the encoded length of the parameter that
/// names it.
fn fill_length_keys(parameters: &[Parameter], values: &mut HashMap<String, FieldValue>) {
    let mut derived = Vec::new();
    for param in parameters {
        let Some(key) = leaf_of(param).and_then(|l| l.length_key_short_name.as_deref()) else {
            continue;
        };
        if values.contains_key(key) {
            continue;
        }
        let Some(name) = param.short_name.as_deref() else {
            continue;
        };
        if let Some(FieldValue::Bytes(b)) = values.get(name) {
            derived.push((key.to_owned(), FieldValue::Int(b.len() as u64)));
        }
    }
    values.extend(derived);
}

fn leaf_of(param: &Parameter) -> Option<&LeafDop> {
    match param.dop.as_ref()? {
        Dop::Leaf(leaf) => Some(leaf),
        _ => None,
    }
}

/// A constant's coded value: TEXTTABLE labels through their scale, everything
/// else as-is. Byte-field constants are hex strings.
fn coded_value(leaf: Option<&LeafDop>, literal: &serde_json::Value) -> Option<u64> {
    let as_number = |v: &serde_json::Value| -> Option<u64> {
        match v {
            serde_json::Value::Number(n) => n.as_u64(),
            serde_json::Value::String(s) => u64::from_str_radix(s, 16).ok(),
            _ => None,
        }
    };
    match leaf.map(|l| l.compu_category.as_str()) {
        Some("TEXTTABLE") => {
            let label = literal.as_str()?;
            leaf?
                .compu_scales
                .iter()
                .find(|s| s.long_name.as_deref() == Some(label))
                .and_then(|s| as_number(&s.lower_limit))
        }
        _ => as_number(literal),
    }
}

fn to_be(value: u64, width: usize) -> Vec<u8> {
    let full = value.to_be_bytes();
    if width >= full.len() {
        let mut out = vec![0u8; width - full.len()];
        out.extend_from_slice(&full);
        out
    } else {
        full[full.len() - width..].to_vec()
    }
}

fn be_to_u64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0u64, |acc, b| (acc << 8) | *b as u64)
}

fn grow(buf: &mut Vec<u8>, len: usize) {
    if buf.len() < len {
        buf.resize(len, 0);
    }
}
