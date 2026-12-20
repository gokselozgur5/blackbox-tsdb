use std::collections::{BTreeMap, HashMap};

use blackbox_wal::SeriesId;

use crate::{PostingList, StringId, TagDictionary, TagRef};

/// Equality or set membership on one tag key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TagPredicate {
    Equal { key: String, value: String },
    AnyOf { key: String, values: Vec<String> },
}

/// Inverted tag index over series identifiers.
#[derive(Debug, Default)]
pub struct TagIndex {
    dictionary: TagDictionary,
    postings: BTreeMap<(StringId, StringId), PostingList>,
    series: BTreeMap<SeriesId, Vec<TagRef>>,
    ids: HashMap<String, StringId>,
}

impl TagIndex {
    /// Creates an empty tag index.
    pub fn new() -> Self {
        Self::default()
    }
}
