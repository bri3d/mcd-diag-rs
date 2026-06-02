//! PBL `.key` index reader + `.db` object-stream extraction.
//!
//! An MCD pool is a `<name>.key` / `<name>.db` file pair. The `.key` file is
//! a PBL ("Program Base Library") B-tree key file mapping a 4-byte DJB2 hash
//! of an ObjectID to a [`Locator`]; the `.db` file is a flat concatenation of
//! zlib streams, one decompressed object per locator.
//!
//! [`Pool`] is the entry point: `Pool::open` parses the index and reads the
//! `.db` blob, after which [`Pool::object`] / [`Pool::objects`] yield
//! decompressed object bytes. The [`KeyFile`] parser is pure Rust — no FFI,
//! no global state — so pools can be opened concurrently.

mod error;
mod keyfile;
mod locator;
mod pool;

pub use error::{PblError, Result};
pub use keyfile::KeyFile;
pub use locator::Locator;
pub use pool::Pool;
