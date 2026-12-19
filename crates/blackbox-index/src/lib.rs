//! Stable identifiers for catalog tag strings.
#![forbid(unsafe_code)]

mod dictionary;
pub use dictionary::{DictionaryError, StringId, TagDictionary, TagRef};

mod format;

pub use format::FormatError;

mod persist;

pub use persist::PersistenceError;
