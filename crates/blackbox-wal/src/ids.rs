use std::collections::{btree_map::Entry, BTreeMap};
use std::fmt;

use crate::{ChannelKey, SeriesId};

/// All series identifiers in the registry have been allocated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SeriesIdExhausted;

impl fmt::Display for SeriesIdExhausted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("series identifiers exhausted")
    }
}

impl std::error::Error for SeriesIdExhausted {}

/// In-memory channel registrations with identifiers assigned in insertion order.
#[derive(Debug)]
pub struct SeriesRegistry {
    entries: BTreeMap<ChannelKey, SeriesId>,
    next: Option<u32>,
}

impl Default for SeriesRegistry {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            next: Some(0),
        }
    }
}

impl SeriesRegistry {
    /// Returns the channel's identifier, allocating one if needed.
    /// Existing registrations remain available after exhaustion.
    pub fn register(&mut self, key: ChannelKey) -> Result<SeriesId, SeriesIdExhausted> {
        match self.entries.entry(key) {
            Entry::Occupied(entry) => Ok(*entry.get()),
            Entry::Vacant(entry) => {
                let next = self.next.ok_or(SeriesIdExhausted)?;
                let id = *entry.insert(SeriesId(next));
                self.next = next.checked_add(1);
                Ok(id)
            }
        }
    }
}
