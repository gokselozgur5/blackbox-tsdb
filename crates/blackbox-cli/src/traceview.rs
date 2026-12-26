use std::path::Path;

use blackbox_query::lttb::downsample;
use blackbox_segment::blocks::Sample;
use blackbox_wal::SeriesId;

use crate::range::{stream_range, RangeError};

/// Read one series over an inclusive range, oldest first, without writing.
///
/// At most `columns` points are returned, keeping both ends of the range.
/// One column keeps the newest point and zero columns keep none.
pub fn trace_points(
    dir: &Path,
    series: SeriesId,
    start_ns: i64,
    end_ns: i64,
    columns: usize,
) -> Result<Vec<Sample>, RangeError> {
    let traces = read_traces(dir, &[series], start_ns, end_ns)?;
    Ok(fit(&traces[0], columns))
}

/// Read every requested series from one snapshot, each in time order.
fn read_traces(
    dir: &Path,
    series: &[SeriesId],
    start_ns: i64,
    end_ns: i64,
) -> Result<Vec<Vec<Sample>>, RangeError> {
    // A repeated channel would be replayed twice, so request each one once.
    let mut channels = series.to_vec();
    channels.sort_by_key(|id| id.0);
    channels.dedup();
    let mut rows = Vec::new();
    stream_range(dir, start_ns, end_ns, &channels, &mut rows)?;
    Ok(series.iter().map(|id| decode(&rows, id.0)).collect())
}

fn decode(rows: &[u8], series: u32) -> Vec<Sample> {
    let mut samples: Vec<_> = rows
        .as_chunks::<20>()
        .0
        .iter()
        .filter(|row| row[..4] == series.to_le_bytes())
        .map(|row| Sample {
            t_ns: i64::from_le_bytes(std::array::from_fn(|i| row[4 + i])),
            value: f64::from_le_bytes(std::array::from_fn(|i| row[12 + i])),
        })
        .collect();
    // The head log keeps arrival order, which may not be time order.
    samples.sort_by_key(|sample| sample.t_ns);
    samples
}

fn fit(samples: &[Sample], columns: usize) -> Vec<Sample> {
    downsample(samples, columns).unwrap_or_else(|_| {
        // Downsampling needs three points, so narrower views keep the ends.
        let ends = [samples[0], samples[samples.len() - 1]];
        ends[2 - columns..].to_vec()
    })
}
