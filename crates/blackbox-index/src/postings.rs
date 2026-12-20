use std::collections::{btree_map::Entry, BTreeMap};

use blackbox_wal::SeriesId;

use crate::container::Container;

/// An in-memory, compressed set of series identifiers.
#[derive(Clone, Debug, Default)]
pub struct PostingList {
    containers: BTreeMap<u16, Container>,
    len: usize,
}

impl PostingList {
    /// Creates an empty posting list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts an identifier and returns whether it was absent.
    pub fn insert(&mut self, id: SeriesId) -> bool {
        let inserted = self
            .containers
            .entry((id.0 >> 16) as u16)
            .or_default()
            .insert(id.0 as u16);
        self.len += usize::from(inserted);
        inserted
    }

    /// Removes an identifier and returns whether it was present.
    pub fn remove(&mut self, id: SeriesId) -> bool {
        let Entry::Occupied(mut entry) = self.containers.entry((id.0 >> 16) as u16) else {
            return false;
        };
        let removed = entry.get_mut().remove(id.0 as u16);
        if entry.get().is_empty() {
            entry.remove();
        }
        self.len -= usize::from(removed);
        removed
    }

    /// Returns whether the posting list has no identifiers.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the number of identifiers in the posting list.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns whether the posting list contains an identifier.
    pub fn contains(&self, id: SeriesId) -> bool {
        self.containers
            .get(&((id.0 >> 16) as u16))
            .is_some_and(|container| container.contains(id.0 as u16))
    }

    /// Returns the number of occupied 16-bit containers.
    pub fn container_count(&self) -> usize {
        self.containers.len()
    }

    /// Iterates over identifiers in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = SeriesId> + '_ {
        self.containers.iter().flat_map(|(&high, container)| {
            container
                .iter()
                .map(move |low| SeriesId((u32::from(high) << 16) | u32::from(low)))
        })
    }
}
