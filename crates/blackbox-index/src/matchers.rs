use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};

use blackbox_wal::{ChannelKey, SeriesId};

use crate::view::FrozenIndex;
use crate::{DictionaryError, PostingList, StringId, TagDictionary, TagRef};

/// Equality or set membership on one tag key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TagPredicate {
    Equal { key: String, value: String },
    AnyOf { key: String, values: Vec<String> },
}

/// Inverted tag index over series identifiers.
#[derive(Debug)]
pub struct TagIndex {
    dictionary: TagDictionary,
    postings: BTreeMap<(StringId, StringId), PostingList>,
    series: BTreeMap<SeriesId, Vec<TagRef>>,
    ids: HashMap<String, StringId>,
    published: RefCell<Arc<FrozenIndex>>,
    retired: RefCell<Vec<Weak<FrozenIndex>>>,
    dirty: Cell<bool>,
}

impl Default for TagIndex {
    fn default() -> Self {
        Self {
            dictionary: TagDictionary::default(),
            postings: BTreeMap::new(),
            series: BTreeMap::new(),
            ids: HashMap::new(),
            published: RefCell::new(Arc::new(FrozenIndex::default())),
            retired: RefCell::new(Vec::new()),
            dirty: Cell::new(false),
        }
    }
}

impl TagIndex {
    /// Creates an empty tag index.
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuilds a disposable index from recovered catalog records.
    ///
    /// Records may arrive in any order. Each record carries the series ID
    /// assigned by the catalog.
    pub fn from_catalog_records<'a>(
        records: impl IntoIterator<Item = (SeriesId, &'a ChannelKey)>,
    ) -> Result<Self, DictionaryError> {
        let mut index = Self::new();
        for (id, channel) in records {
            index.insert(id, channel)?;
        }
        Ok(index)
    }

    /// Indexes a series and replaces any previous tags for the same identifier.
    pub fn insert(&mut self, id: SeriesId, channel: &ChannelKey) -> Result<(), DictionaryError> {
        let tags = self.dictionary.intern_tags(channel)?;
        for tag in &tags {
            if let Ok((key, value)) = self.dictionary.resolve_tag(*tag) {
                self.ids.insert(key.to_owned(), tag.key);
                self.ids.insert(value.to_owned(), tag.value);
            }
        }
        self.retract(id);
        for &tag in &tags {
            self.postings
                .entry((tag.key, tag.value))
                .or_default()
                .insert(id);
        }
        self.series.insert(id, tags);
        if self.readers_live() {
            self.publish();
        } else {
            self.dirty.set(true);
        }
        Ok(())
    }

    fn readers_live(&self) -> bool {
        Arc::strong_count(&self.published.borrow()) > 1
            || self
                .retired
                .borrow()
                .iter()
                .any(|weak| weak.strong_count() > 0)
    }

    fn ensure_published(&self) {
        if self.dirty.get() {
            self.publish();
        }
    }

    fn publish(&self) {
        let mut published = self.published.borrow_mut();
        let mut retired = self.retired.borrow_mut();
        retired.push(Arc::downgrade(&published));
        *published = Arc::new(self.freeze());
        retired.retain(|weak| weak.strong_count() > 0);
        self.dirty.set(false);
    }

    /// Returns whether a retired generation is still held by a reader.
    pub fn holds_obsolete_generation(&self) -> bool {
        self.retired
            .borrow()
            .iter()
            .any(|weak| weak.strong_count() > 0)
    }

    fn retract(&mut self, id: SeriesId) {
        let Some(previous) = self.series.remove(&id) else {
            return;
        };
        for tag in previous {
            let key = (tag.key, tag.value);
            if let Some(list) = self.postings.get_mut(&key) {
                list.remove(id);
                if list.is_empty() {
                    self.postings.remove(&key);
                }
            }
        }
    }

    /// Returns sorted unique identifiers that satisfy every predicate.
    pub fn select(&self, predicates: &[TagPredicate]) -> Vec<SeriesId> {
        select_maps(&self.series, &self.postings, &self.ids, predicates)
    }

    pub(crate) fn freeze(&self) -> crate::view::FrozenIndex {
        crate::view::FrozenIndex {
            series: self.series.clone(),
            postings: self.postings.clone(),
            ids: self.ids.clone(),
        }
    }

    /// Pins a matcher to the current published generation.
    pub fn view(&self) -> crate::MatcherView {
        self.ensure_published();
        crate::MatcherView::pin(Arc::clone(&self.published.borrow()))
    }

    pub(crate) fn published(&self) -> Arc<FrozenIndex> {
        self.ensure_published();
        Arc::clone(&self.published.borrow())
    }
}

pub(crate) fn select_maps(
    series: &BTreeMap<SeriesId, Vec<TagRef>>,
    postings: &BTreeMap<(StringId, StringId), PostingList>,
    ids: &HashMap<String, StringId>,
    predicates: &[TagPredicate],
) -> Vec<SeriesId> {
    if predicates.is_empty() {
        return series.keys().copied().collect();
    }
    let mut order: Vec<&TagPredicate> = predicates.iter().collect();
    order.sort_by_key(|predicate| estimate(postings, ids, predicate));
    let mut matched = evaluate_one(postings, ids, order[0]);
    for predicate in &order[1..] {
        if matched.is_empty() {
            break;
        }
        retain_matching(&mut matched, postings, ids, predicate);
    }
    matched
}

fn retain_matching(
    matched: &mut Vec<SeriesId>,
    postings: &BTreeMap<(StringId, StringId), PostingList>,
    ids: &HashMap<String, StringId>,
    predicate: &TagPredicate,
) {
    match predicate {
        TagPredicate::Equal { key, value } => {
            let list = posting_list(postings, ids, key, value);
            matched.retain(|&id| list.is_some_and(|list| list.contains(id)));
        }
        TagPredicate::AnyOf { key, values } => {
            let lists: Vec<_> = values
                .iter()
                .map(|value| posting_list(postings, ids, key, value))
                .collect();
            matched.retain(|&id| {
                lists
                    .iter()
                    .any(|list| list.is_some_and(|list| list.contains(id)))
            });
        }
    }
}

fn estimate(
    postings: &BTreeMap<(StringId, StringId), PostingList>,
    ids: &HashMap<String, StringId>,
    predicate: &TagPredicate,
) -> usize {
    match predicate {
        TagPredicate::Equal { key, value } => list_len(postings, ids, key, value),
        TagPredicate::AnyOf { key, values } => values
            .iter()
            .map(|value| list_len(postings, ids, key, value))
            .sum(),
    }
}

fn posting_list<'a>(
    postings: &'a BTreeMap<(StringId, StringId), PostingList>,
    ids: &HashMap<String, StringId>,
    key: &str,
    value: &str,
) -> Option<&'a PostingList> {
    let (&key, &value) = (ids.get(key)?, ids.get(value)?);
    postings.get(&(key, value))
}

fn list_len(
    postings: &BTreeMap<(StringId, StringId), PostingList>,
    ids: &HashMap<String, StringId>,
    key: &str,
    value: &str,
) -> usize {
    posting_list(postings, ids, key, value)
        .map(PostingList::len)
        .unwrap_or(0)
}

fn evaluate_one(
    postings: &BTreeMap<(StringId, StringId), PostingList>,
    ids: &HashMap<String, StringId>,
    predicate: &TagPredicate,
) -> Vec<SeriesId> {
    match predicate {
        TagPredicate::Equal { key, value } => ids_for(postings, ids, key, value),
        TagPredicate::AnyOf { key, values } => {
            let estimate = estimate(postings, ids, predicate);
            let mut matched = Vec::with_capacity(estimate);
            for value in values {
                matched.extend(ids_for(postings, ids, key, value));
            }
            matched.sort_unstable();
            matched.dedup();
            matched
        }
    }
}

fn ids_for(
    postings: &BTreeMap<(StringId, StringId), PostingList>,
    ids: &HashMap<String, StringId>,
    key: &str,
    value: &str,
) -> Vec<SeriesId> {
    let Some(list) = posting_list(postings, ids, key, value) else {
        return Vec::new();
    };
    let mut matched = Vec::with_capacity(list.len());
    matched.extend(list.iter());
    matched
}
