//! The MCD/ODX object layer: `DbStream` (a forward-consuming little-endian
//! reader) and the ~77 type-specific object loaders that parse a decompressed
//! `.db` object into a typed [`Value`] tree.
//!
//! [`load_object`] is the entry point — give it a decompressed object and the
//! project [`StringStorage`](mcd_strings::StringStorage) and it returns the
//! parsed tree, verifying the object is fully consumed.

mod common;
mod dispatch;
mod enums;
mod error;
mod loaders;
mod printer;
mod stream;
mod value;

pub use dispatch::{load_object, load_object_from_stream, load_object_if_exists, object_type_name};
pub use error::{ObjError, Result};
pub use printer::print_value;
pub use stream::DbStream;
pub use value::{Object, Value};
