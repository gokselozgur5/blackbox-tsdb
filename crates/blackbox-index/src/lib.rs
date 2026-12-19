//! Stable identifiers and posting lists for catalog tags.
#![forbid(unsafe_code)]

mod container;
mod dictionary;
mod format;
mod persist;
mod postings;

pub use dictionary::{DictionaryError, StringId, TagDictionary, TagRef};
pub use format::FormatError;
pub use persist::PersistenceError;

pub use postings::PostingList;
