use std::{io::Write, path::Path};

use blackbox_query::{
    asof::{backward, backward_report, AsofOutcome},
    lttb::downsample,
};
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

/// Return the `(min, max)` of one series for each of `columns` time slices.
///
/// The inclusive range is cut into equal slices, so every sample counts and a
/// slice without samples is `None`. The recording is only read.
/// A NaN sample makes both extrema of its slice NaN.
pub fn trace_envelope(
    dir: &Path,
    series: SeriesId,
    start_ns: i64,
    end_ns: i64,
    columns: usize,
) -> Result<Vec<Option<(f64, f64)>>, RangeError> {
    let traces = read_traces(dir, &[series], start_ns, end_ns)?;
    let mut envelope = vec![None; columns];
    // The wide type holds the length of the whole timestamp range.
    let span = i128::from(end_ns) - i128::from(start_ns) + 1;
    for sample in &traces[0] {
        let offset = i128::from(sample.t_ns) - i128::from(start_ns);
        let column = (offset * columns as i128 / span) as usize;
        // Zero columns have no slot for any sample.
        if let Some(slot) = envelope.get_mut(column) {
            let (low, high) = slot.unwrap_or((sample.value, sample.value));
            // `f64::min` and `f64::max` skip NaN, so carry it explicitly.
            *slot = Some(if low.is_nan() || sample.value.is_nan() {
                (f64::NAN, f64::NAN)
            } else {
                (low.min(sample.value), high.max(sample.value))
            });
        }
    }
    Ok(envelope)
}

/// Write up to `columns` rows of the first series with the others aligned to it.
///
/// Each other series shows its last value in the range at or before the row
/// time, or `-` when it has none. The recording is only read.
pub fn trace_view(
    dir: &Path,
    series: &[SeriesId],
    start_ns: i64,
    end_ns: i64,
    columns: usize,
    mut out: impl Write,
) -> Result<(), RangeError> {
    let traces = read_traces(dir, series, start_ns, end_ns)?;
    let Some((first, others)) = traces.split_first() else {
        return out.flush().map_err(RangeError::Output);
    };
    let base = fit(first, columns);
    let aligned: Vec<_> = others.iter().map(|o| backward(&base, o, None)).collect();
    write!(out, "t_ns").map_err(RangeError::Output)?;
    for id in series {
        write!(out, " series_{}", id.0).map_err(RangeError::Output)?;
    }
    writeln!(out).map_err(RangeError::Output)?;
    for (row, sample) in base.iter().enumerate() {
        write!(out, "{} {}", sample.t_ns, sample.value).map_err(RangeError::Output)?;
        for column in &aligned {
            match column[row].right {
                Some(other) => write!(out, " {}", other.value),
                None => write!(out, " -"),
            }
            .map_err(RangeError::Output)?;
        }
        writeln!(out).map_err(RangeError::Output)?;
    }
    out.flush().map_err(RangeError::Output)?;
    Ok(())
}

/// Write one line per series with its reading at the cursor time `at_ns`.
///
/// A line is `exact` or `held` with the sample time, value and age, or `stale`
/// or `missing` with dashes. No sample after the cursor is read. The maximum
/// age is inclusive, `None` disables it and a negative value rejects every
/// candidate. The recording is only read.
pub fn trace_cursor(
    dir: &Path,
    series: &[SeriesId],
    at_ns: i64,
    max_age_ns: Option<i64>,
    mut out: impl Write,
) -> Result<(), RangeError> {
    let traces = read_traces(dir, series, i64::MIN, at_ns)?;
    let cursor = [Sample {
        t_ns: at_ns,
        value: 0.0,
    }];
    for (id, trace) in series.iter().zip(&traces) {
        let id = id.0;
        match backward_report(&cursor, trace, max_age_ns)[0].outcome {
            AsofOutcome::Matched { right, age_ns } => {
                let state = if age_ns == 0 { "exact" } else { "held" };
                let Sample { t_ns, value } = right;
                writeln!(out, "series_{id} {state} {t_ns} {value} {age_ns}")
            }
            AsofOutcome::Stale => writeln!(out, "series_{id} stale - - -"),
            AsofOutcome::NoHistory => writeln!(out, "series_{id} missing - - -"),
        }
        .map_err(RangeError::Output)?;
    }
    out.flush().map_err(RangeError::Output)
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
