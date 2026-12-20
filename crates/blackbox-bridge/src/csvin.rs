//! CSV import into validated engine writes.

use blackbox_wal::SeriesId;
use std::collections::HashMap;

/// Known channel names mapped to catalog series identifiers.
#[derive(Clone, Debug, Default)]
pub struct CsvSchema {
    channels: HashMap<String, SeriesId>,
}

impl CsvSchema {
    /// Creates an empty schema.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the series that receives samples for `name`.
    pub fn insert(&mut self, name: impl Into<String>, series: SeriesId) {
        self.channels.insert(name.into(), series);
    }

    /// Looks up a channel after CSV unquoting.
    pub fn series(&self, name: &str) -> Option<SeriesId> {
        self.channels.get(name).copied()
    }
}

/// A CSV import could not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CsvInError {
    Io,
    Header,
    Malformed { row: usize },
    UnknownChannel { row: usize },
    Write { row: usize },
}
