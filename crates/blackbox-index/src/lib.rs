//! Stable identifiers for catalog tag strings.
#![forbid(unsafe_code)]

mod dictionary;
pub use dictionary::{DictionaryError, StringId, TagDictionary, TagRef};
