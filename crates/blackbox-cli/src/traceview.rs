use std::path::Path;

use blackbox_segment::blocks::Sample;
use blackbox_wal::SeriesId;

use crate::range::{stream_range, RangeError};

/// Read one series over an inclusive range, oldest first, without writing.
pub fn trace_points(
    dir: &Path,
    series: SeriesId,
    start_ns: i64,
    end_ns: i64,
) -> Result<Vec<Sample>, RangeError> {
    let mut rows = Vec::new();
    stream_range(dir, start_ns, end_ns, &[series], &mut rows)?;
    let mut samples: Vec<_> = rows
        .as_chunks::<20>()
        .0
        .iter()
        .map(|row| Sample {
            t_ns: i64::from_le_bytes(std::array::from_fn(|i| row[4 + i])),
            value: f64::from_le_bytes(std::array::from_fn(|i| row[12 + i])),
        })
        .collect();
    // The head log keeps arrival order, which may not be time order.
    samples.sort_by_key(|sample| sample.t_ns);
    Ok(samples)
}
