use std::collections::BTreeMap;

use blackbox_wal::SeriesId;

/// An in-memory, compressed set of series identifiers.
#[derive(Debug, Default)]
pub struct PostingList {
    containers: BTreeMap<u16, Vec<u16>>,
}

impl PostingList {
    /// Creates an empty posting list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts an identifier and returns whether it was absent.
    pub fn insert(&mut self, id: SeriesId) -> bool {
        let members = self.containers.entry((id.0 >> 16) as u16).or_default();
        let low = id.0 as u16;
        match members.binary_search(&low) {
            Ok(_) => false,
            Err(index) => {
                members.insert(index, low);
                true
            }
        }
    }

    /// Iterates over identifiers in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = SeriesId> + '_ {
        self.containers.iter().flat_map(|(&high, container)| {
            container
                .iter()
                .copied()
                .map(move |low| SeriesId((u32::from(high) << 16) | u32::from(low)))
        })
    }
}
