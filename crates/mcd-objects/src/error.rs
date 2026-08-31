/// Errors from parsing a decompressed `.db` object stream.
#[derive(Debug, thiserror::Error)]
pub enum ObjError {
    #[error("unexpected end of object stream: need {need} bytes at offset {pos}, have {len}")]
    UnexpectedEof { pos: usize, need: usize, len: usize },
    #[error("bad numeric size {0} (expected 1, 2, or 4)")]
    BadNumericSize(usize),
    #[error("unknown object type tag {0:#06x}")]
    UnknownTag(u16),
    #[error("invalid object-exists flag {0} (expected 0 or 1)")]
    BadExistsFlag(u8),
    #[error("invalid {enum_name} enum value {value:#x}")]
    BadEnum { enum_name: &'static str, value: u32 },
    #[error("native string stored as a hash (unsupported)")]
    NativeStringHash,
    #[error("{object}: {detail}")]
    Assert {
        object: &'static str,
        detail: String,
    },
    #[error(
        "object {object} not fully consumed: {remaining} bytes left (expected 3-byte trailer)"
    )]
    Trailing { object: String, remaining: usize },
}

pub type Result<T> = std::result::Result<T, ObjError>;

impl ObjError {
    pub(crate) fn assert(object: &'static str, detail: impl Into<String>) -> ObjError {
        ObjError::Assert {
            object,
            detail: detail.into(),
        }
    }
}
