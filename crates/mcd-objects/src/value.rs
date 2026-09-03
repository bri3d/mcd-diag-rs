//! The dynamic value tree produced by the object loaders.
//!
//! `Object` is insertion-ordered: field order is significant and the
//! `printer` output preserves it.

/// A parsed value: scalar, byte blob, list, or ordered object.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Obj(Object),
}

/// Builds an [`Object`] inline; values are evaluated in field order, so
/// stream reads inside it happen in the order written.
macro_rules! obj {
    ($($key:literal : $val:expr),* $(,)?) => {{
        let mut o = $crate::value::Object::new();
        $( o.set($key, $val); )*
        o
    }};
}
pub(crate) use obj;

/// Insertion-ordered string-keyed map.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Object {
    fields: Vec<(String, Value)>,
}

impl Object {
    pub fn new() -> Object {
        Object::default()
    }

    /// Insert, or overwrite in place keeping the key's position.
    pub fn set(&mut self, key: &str, val: impl Into<Value>) {
        let val = val.into();
        match self.fields.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = val,
            None => self.fields.push((key.to_string(), val)),
        }
    }

    /// Insert `key` as the first field (used to stamp `#OBJECT_TYPE`).
    pub fn prepend(&mut self, key: &str, val: impl Into<Value>) {
        self.fields.insert(0, (key.to_string(), val.into()));
    }

    /// Merge `other`'s fields.
    pub fn extend(&mut self, other: Object) {
        for (k, v) in other.fields {
            self.set(&k, v);
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.fields.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.fields.iter().any(|(k, _)| k == key)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.fields.iter().map(|(k, v)| (k.as_str(), v))
    }

    pub fn len(&self) -> usize {
        self.fields.len()
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
}

impl Value {
    /// The `#OBJECT_TYPE` tag of an object value, if any.
    pub fn object_type(&self) -> Option<&str> {
        match self {
            Value::Obj(o) => match o.get("#OBJECT_TYPE") {
                Some(Value::Str(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn as_obj(&self) -> Option<&Object> {
        match self {
            Value::Obj(o) => Some(o),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// Unwrap to an `Object`. Caller must already know this value is an
    /// object (it's `Obj` by construction — e.g. via a base loader); panics
    /// on any other variant.
    pub(crate) fn into_obj(self) -> Object {
        match self {
            Value::Obj(o) => o,
            other => panic!("expected object value, got {other:?}"),
        }
    }
}

impl From<Object> for Value {
    fn from(o: Object) -> Value {
        Value::Obj(o)
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}
impl From<i64> for Value {
    fn from(i: i64) -> Value {
        Value::Int(i)
    }
}
impl From<f64> for Value {
    fn from(f: f64) -> Value {
        Value::Float(f)
    }
}
impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Str(s)
    }
}
impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Str(s.to_string())
    }
}
impl From<Vec<Value>> for Value {
    fn from(l: Vec<Value>) -> Value {
        Value::List(l)
    }
}
/// `None` → `Null`, `Some(s)` → `Str` — the common "optional pooled string".
impl From<Option<String>> for Value {
    fn from(o: Option<String>) -> Value {
        match o {
            Some(s) => Value::Str(s),
            None => Value::Null,
        }
    }
}
/// An optional already-built value (`None` → `Null`).
impl From<Option<Value>> for Value {
    fn from(o: Option<Value>) -> Value {
        o.unwrap_or(Value::Null)
    }
}
