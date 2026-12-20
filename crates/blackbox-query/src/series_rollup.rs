//! Independent windowed rollups over interleaved series samples.

use crate::aggregate::{aggregate, AggregateError, WindowAggregate};
use crate::merge::MergedSample;
use crate::windows::WindowError;
use blackbox_segment::blocks::SeriesId;
use std::collections::BTreeMap;

/// One occupied window for one series.
pub type SeriesRollup = (SeriesId, WindowAggregate);

/// Accumulate independent rollups for each series in a mixed replay.
///
/// Samples for one series must appear with nondecreasing timestamps.
/// Other series may be interleaved. Each series is aggregated on the same
/// epoch-aligned window grid as [`aggregate`]. Empty input returns no rows.
/// Windows with no samples for a series are omitted for that series.
/// Rows are ordered by ascending series identifier, then by window.
///
/// # Errors
///
/// Returns [`AggregateError::Window`] when the width is not positive or a
/// window edge overflows `i64`.
pub fn series_rollup(
    samples: &[MergedSample],
    width: i64,
) -> Result<Vec<SeriesRollup>, AggregateError> {
    if samples.is_empty() {
        if width <= 0 {
            return Err(WindowError::NonPositiveWidth { width }.into());
        }
        return Ok(Vec::new());
    }
    let mut columns: BTreeMap<SeriesId, (Vec<i64>, Vec<f64>)> = BTreeMap::new();
    for &(series, sample) in samples {
        let (timestamps, values) = columns.entry(series).or_default();
        timestamps.push(sample.t_ns);
        values.push(sample.value);
    }
    let mut rows = Vec::new();
    for (series, (timestamps, values)) in columns {
        for row in aggregate(&timestamps, &values, width)? {
            rows.push((series, row));
        }
    }
    Ok(rows)
}
