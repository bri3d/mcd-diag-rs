//! Renders a `Value` tree as readable indented text for the CLI
//! `dump-pool` / `dump-objects` debug commands. A debug aid for eyeballing
//! raw MCD pool objects — its own clean format, deliberately *not* a
//! reproduction of the legacy Python `pprint` dump.
//!
//! Shape:
//!
//! ```text
//! ObjectName
//!   did: 697 (0x2B9)
//!   long_name: "Activating start/stop"
//!   raw: <4 bytes> DE AD BE EF
//!   dop:
//!     compu_category: "TEXTTABLE"
//!   compu_scales [2]:
//!     - 1
//!     - "Audi"
//! ```
//!
//! * objects → a header line, then `key: …` children indented two spaces;
//! * lists → `name [N]:`, then each element as `- …` (scalar) or an
//!   indexed `[i]:` block (nested object / list);
//! * integers print decimal, with a `(0x…)` annotation once `|n| >= 10`
//!   (pool data is full of ids / offsets where hex is what you want);
//! * strings are quoted so leading / trailing whitespace is visible;
//! * `bytes` print as `<N bytes>` followed by space-separated hex, truncated
//!   past 32 bytes.

use std::fmt::Write;

use crate::value::Value;

const INDENT: &str = "  ";
/// Hex bytes shown before a blob is truncated with `…`.
const MAX_BYTES: usize = 32;

/// Render `value` under the given display `name`.
pub fn print_value(value: &Value, name: &str) -> String {
    let mut out = String::new();
    print_root(value, name, &mut out);
    out
}

/// Top-level entry: an object/list prints `name` as a bare heading and then
/// its children; a bare scalar prints `name: scalar` on one line.
fn print_root(value: &Value, name: &str, out: &mut String) {
    match value {
        Value::Obj(o) => {
            writeln!(out, "{name}").unwrap();
            for (k, v) in o.iter() {
                print_field(k, v, 1, out);
            }
        }
        Value::List(l) => {
            writeln!(out, "{name} [{}]:", l.len()).unwrap();
            print_list_items(l, 1, out);
        }
        scalar => writeln!(out, "{name}: {}", scalar_text(scalar)).unwrap(),
    }
}

/// Render `key: value` (or a `key:` heading with indented children) at `level`.
fn print_field(key: &str, value: &Value, level: usize, out: &mut String) {
    indent(level, out);
    match value {
        Value::Obj(o) => {
            if o.is_empty() {
                writeln!(out, "{key}: {{}}").unwrap();
            } else {
                writeln!(out, "{key}:").unwrap();
                for (k, v) in o.iter() {
                    print_field(k, v, level + 1, out);
                }
            }
        }
        Value::List(l) => {
            writeln!(out, "{key} [{}]:", l.len()).unwrap();
            print_list_items(l, level + 1, out);
        }
        scalar => writeln!(out, "{key}: {}", scalar_text(scalar)).unwrap(),
    }
}

/// Render the elements of a list at `level`: scalars as `- value`, nested
/// objects / lists as an indexed `[i]:` block.
fn print_list_items(items: &[Value], level: usize, out: &mut String) {
    for (i, item) in items.iter().enumerate() {
        match item {
            Value::Obj(o) => {
                indent(level, out);
                if o.is_empty() {
                    writeln!(out, "[{i}]: {{}}").unwrap();
                } else {
                    writeln!(out, "[{i}]:").unwrap();
                    for (k, v) in o.iter() {
                        print_field(k, v, level + 1, out);
                    }
                }
            }
            Value::List(l) => {
                indent(level, out);
                writeln!(out, "[{i}] [{}]:", l.len()).unwrap();
                print_list_items(l, level + 1, out);
            }
            scalar => {
                indent(level, out);
                writeln!(out, "- {}", scalar_text(scalar)).unwrap();
            }
        }
    }
}

fn indent(level: usize, out: &mut String) {
    for _ in 0..level {
        out.push_str(INDENT);
    }
}

/// One-line text for a scalar `Value`. Panics-free; only called on non-Obj /
/// non-List variants.
fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => {
            if i.unsigned_abs() >= 10 {
                // Hex is the two's-complement 64-bit form (negatives wrap).
                format!("{i} (0x{:X})", *i as u64)
            } else {
                i.to_string()
            }
        }
        Value::Float(f) => format!("{f:?}"),
        Value::Str(s) => quote_str(s),
        Value::Bytes(b) => fmt_bytes(b),
        // Unreachable in practice — containers are handled by the callers.
        Value::List(_) | Value::Obj(_) => String::new(),
    }
}

/// Double-quote a string so whitespace is visible, escaping control chars.
fn quote_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `<N bytes> XX XX …` — space-separated hex, truncated past `MAX_BYTES`.
fn fmt_bytes(b: &[u8]) -> String {
    let mut out = format!("<{} bytes>", b.len());
    for byte in b.iter().take(MAX_BYTES) {
        let _ = write!(out, " {byte:02X}");
    }
    if b.len() > MAX_BYTES {
        out.push_str(" …");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Object;

    #[test]
    fn renders_nested_object_and_list() {
        let mut inner = Object::new();
        inner.set("compu_category", "TEXTTABLE");

        let mut root = Object::new();
        root.set("did", 697i64);
        root.set("count", 3i64);
        root.set("long_name", "start/stop");
        root.set("enabled", true);
        root.set("missing", Value::Null);
        root.set("raw", Value::Bytes(vec![0xDE, 0xAD, 0xBE, 0xEF]));
        root.set("dop", Value::Obj(inner));
        root.set(
            "scales",
            Value::List(vec![Value::Int(1), Value::Str("Audi".into())]),
        );

        let text = print_value(&Value::Obj(root), "ObjName");
        let expected = "\
ObjName
  did: 697 (0x2B9)
  count: 3
  long_name: \"start/stop\"
  enabled: true
  missing: null
  raw: <4 bytes> DE AD BE EF
  dop:
    compu_category: \"TEXTTABLE\"
  scales [2]:
    - 1
    - \"Audi\"
";
        assert_eq!(text, expected);
    }

    #[test]
    fn renders_negative_and_empty() {
        let mut root = Object::new();
        root.set("neg", -42i64);
        root.set("empty_obj", Value::Obj(Object::new()));
        root.set("empty_list", Value::List(vec![]));

        let text = print_value(&Value::Obj(root), "X");
        let expected = "\
X
  neg: -42 (0xFFFFFFFFFFFFFFD6)
  empty_obj: {}
  empty_list [0]:
";
        assert_eq!(text, expected);
    }
}
