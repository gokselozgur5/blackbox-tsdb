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

type SampleBounds = (Option<i64>, Option<i64>, usize);

fn schema_tuple(channel: &InspectedChannel) -> (u16, &str, &str, &[u8]) {
    (
        channel.schema_id,
        channel.schema_name.as_str(),
        channel.schema_encoding.as_str(),
        channel.schema_data.as_slice(),
    )
}

fn bounds(samples: &[(u16, Sample)], channel_id: u16) -> SampleBounds {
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

fn merge_bounds(left: SampleBounds, right: SampleBounds) -> SampleBounds {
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

/// Preview channel identities, catalog membership and sample bounds.
///
/// The catalog is only read. Conflicting schema mappings for one identity
/// are reported before any import write.
///
/// A recording in which one channel identity goes back in `log_time` is
/// refused with [`McapInError::OutOfOrder`], as `import_mcap` refuses it.
/// This is reported before a schema conflict.
pub fn plan_mcap<R, C>(
    mut input: R,
    catalog: &SeriesCatalog<'_, C>,
) -> Result<ImportPlan, ImportPlanError>
where
    R: Read,
    C: AppendIo + ?Sized,
{
    let mut bytes = Vec::new();
    input
        .read_to_end(&mut bytes)
        .map_err(|_| ImportPlanError::Recording(McapInError::Io))?;
    let (inspected, samples) = inspect_mcap(&bytes).map_err(ImportPlanError::Recording)?;
    let mut grouped: BTreeMap<ChannelKey, (InspectedChannel, SampleBounds)> = BTreeMap::new();
    for channel in inspected {
        let channel_bounds = bounds(&samples, channel.channel_id);
        match grouped.get(&channel.key) {
            Some((prev, _)) if schema_tuple(prev) != schema_tuple(&channel) => {
                return Err(ImportPlanError::SchemaConflict { key: channel.key });
            }
            Some((_, prev_bounds)) => {
                let merged = merge_bounds(*prev_bounds, channel_bounds);
                grouped.insert(channel.key.clone(), (channel, merged));
            }
            None => {
                grouped.insert(channel.key.clone(), (channel, channel_bounds));
            }
        }
    }
    let mut channels = Vec::new();
    for (key, (_, (min_t_ns, max_t_ns, samples))) in grouped {
        channels.push(PlannedChannel {
            series: catalog.get(&key),
            key,
            min_t_ns,
            max_t_ns,
            samples,
        });
    }
    Ok(ImportPlan { channels })
}
