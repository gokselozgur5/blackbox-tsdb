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
        Self::with_first_id(SeriesId(0))
    }
}

impl SeriesRegistry {
    /// Creates an empty registry whose first allocation is `first_id`.
    ///
    /// The caller must own the identifier range from `first_id` through
    /// `u32::MAX` and ensure it does not overlap another allocation range.
    pub fn with_first_id(first_id: SeriesId) -> Self {
        Self {
            entries: BTreeMap::new(),
            next: Some(first_id.0),
        }
    }

    pub(crate) fn from_entries(entries: BTreeMap<ChannelKey, SeriesId>) -> Self {
        let next = entries
            .values()
            .max()
            .map_or(Some(0), |id| id.0.checked_add(1));
        Self { entries, next }
    }

    pub(crate) fn get(&self, key: &ChannelKey) -> Option<SeriesId> {
        self.entries.get(key).copied()
    }

    pub(crate) fn entries_by_id(&self) -> impl Iterator<Item = (SeriesId, &ChannelKey)> {
        let mut entries: Vec<_> = self.entries.iter().map(|(key, &id)| (id, key)).collect();
        entries.sort_unstable_by_key(|&(id, _)| id);
        entries.into_iter()
    }

    pub(crate) fn next_id(&self) -> Result<SeriesId, SeriesIdExhausted> {
        self.next.map(SeriesId).ok_or(SeriesIdExhausted)
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocates_the_final_identifier_and_preserves_registrations_after_exhaustion() {
        let mut registry = SeriesRegistry {
            next: Some(u32::MAX - 1),
            ..SeriesRegistry::default()
        };
        let penultimate = ChannelKey::new("penultimate", &[]).unwrap();
        let final_key = ChannelKey::new("final", &[]).unwrap();
        let unregistered = ChannelKey::new("unregistered", &[]).unwrap();

        assert_eq!(
            registry.register(penultimate.clone()),
            Ok(SeriesId(u32::MAX - 1))
        );
        assert_eq!(registry.register(final_key.clone()), Ok(SeriesId(u32::MAX)));
        assert_eq!(
            registry.register(unregistered.clone()),
            Err(SeriesIdExhausted)
        );
        assert_eq!(registry.register(penultimate), Ok(SeriesId(u32::MAX - 1)));
        assert_eq!(registry.register(final_key), Ok(SeriesId(u32::MAX)));
        assert_eq!(registry.register(unregistered), Err(SeriesIdExhausted));
    }
}
