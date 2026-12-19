//! Stable identifiers for catalog tag strings.
#![forbid(unsafe_code)]

mod dictionary;
mod format;
mod persist;

pub use dictionary::{DictionaryError, StringId, TagDictionary, TagRef};
pub use format::FormatError;
pub use persist::PersistenceError;
