//! Read-only preview of recording metadata before import writes.

use crate::mcapin::{inspect_mcap, InspectedChannel, McapInError};
use blackbox_wal::{AppendIo, ChannelKey, Sample, SeriesCatalog, SeriesId};
use std::collections::BTreeMap;
use std::io::Read;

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

fn schema_tuple(channel: &InspectedChannel) -> (u16, &str, &str, &[u8]) {
    (
        channel.schema_id,
        channel.schema_name.as_str(),
        channel.schema_encoding.as_str(),
        channel.schema_data.as_slice(),
    )
}

fn bounds(samples: &[(u16, Sample)], channel_id: u16) -> (Option<i64>, Option<i64>, usize) {
    let mut min_t_ns = None;
    let mut max_t_ns = None;
    let mut count = 0usize;
    for (id, sample) in samples {
        if *id != channel_id {
            continue;
        }
        count += 1;
        min_t_ns = Some(min_t_ns.map_or(sample.t_ns, |prev: i64| prev.min(sample.t_ns)));
        max_t_ns = Some(max_t_ns.map_or(sample.t_ns, |prev: i64| prev.max(sample.t_ns)));
    }
    (min_t_ns, max_t_ns, count)
}

fn merge_bounds(
    left: (Option<i64>, Option<i64>, usize),
    right: (Option<i64>, Option<i64>, usize),
) -> (Option<i64>, Option<i64>, usize) {
    let min_t_ns = match (left.0, right.0) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let max_t_ns = match (left.1, right.1) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    (min_t_ns, max_t_ns, left.2 + right.2)
}
