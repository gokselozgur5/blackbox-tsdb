use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use blackbox_wal::SeriesId;

use crate::matchers::{select_maps, TagPredicate};
use crate::{PostingList, StringId, TagRef};

/// Immutable posting maps captured for one catalog generation.
#[derive(Clone, Debug, Default)]
pub(crate) struct FrozenIndex {
    pub(crate) series: BTreeMap<SeriesId, Vec<TagRef>>,
    pub(crate) postings: BTreeMap<(StringId, StringId), PostingList>,
    pub(crate) ids: HashMap<String, StringId>,
}

/// Matcher pinned to one immutable catalog generation.
#[derive(Clone, Debug)]
pub struct MatcherView {
    frozen: Arc<FrozenIndex>,
}

impl MatcherView {
    pub(crate) fn pin(frozen: Arc<FrozenIndex>) -> Self {
        Self { frozen }
    }

    /// Replaces the pinned generation with the catalog's current publication.
    pub fn refresh(&mut self, index: &crate::TagIndex) {
        self.frozen = index.published();
    }

    /// Returns sorted unique identifiers from the pinned generation.
    pub fn select(&self, predicates: &[TagPredicate]) -> Vec<SeriesId> {
        select_maps(
            &self.frozen.series,
            &self.frozen.postings,
            &self.frozen.ids,
            predicates,
        )
    }
}
