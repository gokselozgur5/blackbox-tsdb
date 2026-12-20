//! Read-only preview of recording metadata before import writes.

use crate::mcapin::McapInError;
use blackbox_wal::{ChannelKey, SeriesId};

/// One channel identity observed in a recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedChannel {
    pub key: ChannelKey,
    pub series: Option<SeriesId>,
    pub min_t_ns: Option<i64>,
    pub max_t_ns: Option<i64>,
    pub samples: usize,
}

/// Read-only import preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportPlan {
    pub channels: Vec<PlannedChannel>,
}

/// An import preview could not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportPlanError {
    Recording(McapInError),
    SchemaConflict { key: ChannelKey },
}
