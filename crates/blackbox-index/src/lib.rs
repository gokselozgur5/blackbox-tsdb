//! Stable identifiers and posting lists for catalog tags.
#![forbid(unsafe_code)]

mod container;
mod dictionary;
mod format;
mod matchers;
mod persist;
mod postings;
mod view;

pub use dictionary::{DictionaryError, StringId, TagDictionary, TagRef};
pub use format::FormatError;
pub use matchers::{TagIndex, TagPredicate};
pub use persist::PersistenceError;
pub use view::MatcherView;

pub use postings::{container_reads, reset_container_reads, PostingList};
