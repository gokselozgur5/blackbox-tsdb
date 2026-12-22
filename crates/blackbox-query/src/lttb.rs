//! Largest-triangle-three-buckets downsampling of irregular traces.

use blackbox_segment::blocks::Sample;

/// An error returned when a trace cannot be downsampled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LttbError {
    /// The requested output is below three points while the input is longer.
    ThresholdTooSmall { threshold: usize, samples: usize },
}

impl std::fmt::Display for LttbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::ThresholdTooSmall { threshold, samples } => {
                write!(f, "threshold {threshold} is below 3 for {samples} samples")
            }
        }
    }
}

impl std::error::Error for LttbError {}

fn triangle_area(ax: f64, ay: f64, bx: f64, by: f64, cx: f64, cy: f64) -> f64 {
    ((ax - cx) * (by - ay) - (ax - bx) * (cy - ay)).abs() * 0.5
}

fn bucket_avg(samples: &[Sample], start: usize, end: usize) -> (f64, f64) {
    let len = (end - start) as f64;
    let x = samples[start..end]
        .iter()
        .map(|sample| sample.t_ns as f64)
        .sum::<f64>()
        / len;
    let y = samples[start..end]
        .iter()
        .map(|sample| sample.value)
        .sum::<f64>()
        / len;
    (x, y)
}

fn select(samples: &[Sample], threshold: usize) -> Vec<Sample> {
    let every = (samples.len() - 2) as f64 / (threshold - 2) as f64;
    let mut out = Vec::with_capacity(threshold);
    out.push(samples[0]);
    let mut selected = 0usize;
    for bucket in 0..threshold - 2 {
        let start = (bucket as f64 * every).floor() as usize + 1;
        let end = ((bucket + 1) as f64 * every).floor() as usize + 1;
        let mut avg_end = ((bucket + 2) as f64 * every).floor() as usize + 1;
        if avg_end > samples.len() {
            avg_end = samples.len();
        }
        let (avg_x, avg_y) = bucket_avg(samples, end, avg_end);
        let mut best = start;
        let mut best_area = -1.0;
        for (offset, point) in samples[start..end].iter().enumerate() {
            let area = triangle_area(
                samples[selected].t_ns as f64,
                samples[selected].value,
                point.t_ns as f64,
                point.value,
                avg_x,
                avg_y,
            );
            if area > best_area {
                best_area = area;
                best = start + offset;
            }
        }
        out.push(samples[best]);
        selected = best;
    }
    out.push(samples[samples.len() - 1]);
    out
}

/// Downsample an irregular trace by largest triangle area.
///
/// The first and last samples are kept exactly. Input is left unchanged.
/// When `samples.len() <= threshold`, every sample is returned.
/// Tied triangle areas keep the earliest sample in the bucket.
///
/// # Errors
///
/// Returns [`LttbError::ThresholdTooSmall`] when `threshold < 3` and the
/// input is longer than `threshold`.
pub fn downsample(samples: &[Sample], threshold: usize) -> Result<Vec<Sample>, LttbError> {
    if samples.len() <= threshold {
        return Ok(samples.to_vec());
    }
    if threshold < 3 {
        return Err(LttbError::ThresholdTooSmall {
            threshold,
            samples: samples.len(),
        });
    }
    Ok(select(samples, threshold))
}

/// A downsampled point and whether it starts a new run after a gap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GapPoint {
    pub sample: Sample,
    pub break_before: bool,
}

/// The viewport cannot fit every run's endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GapBudgetError {
    pub threshold: usize,
    pub minimum: usize,
}

impl std::fmt::Display for GapBudgetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "threshold {} is below the required {}",
            self.threshold, self.minimum
        )
    }
}

impl std::error::Error for GapBudgetError {}

/// Downsample a timestamp-ordered trace within each contiguous run.
///
/// A gap strictly larger than `max_gap_ns` starts a new run. Each run keeps
/// its endpoints or its sole sample. The break marker uses no extra budget.
/// Remaining slots are apportioned by each run's number of interior samples.
///
/// # Errors
///
/// Returns the required minimum when the point budget cannot keep all endpoints.
pub fn downsample_with_gaps(
    samples: &[Sample],
    threshold: usize,
    max_gap_ns: u64,
) -> Result<Vec<GapPoint>, GapBudgetError> {
    let runs = || samples.chunk_by(|a, b| a.t_ns.abs_diff(b.t_ns) <= max_gap_ns);
    let minimum: usize = runs().map(|run| run.len().min(2)).sum();
    if threshold < minimum {
        return Err(GapBudgetError { threshold, minimum });
    }

    let budget = threshold.min(samples.len());
    let interior = (samples.len() - minimum).max(1);
    let extra = budget - minimum;
    let prorate = |count: usize| ((count as u128 * extra as u128) / interior as u128) as usize;
    let mut seen = 0;
    let mut out = Vec::with_capacity(budget);
    for (index, run) in runs().enumerate() {
        let endpoints = run.len().min(2);
        let prior = prorate(seen);
        seen += run.len() - endpoints;
        let limit = endpoints + prorate(seen) - prior;
        let keep = if limit == run.len() {
            run.to_vec()
        } else if limit == 2 {
            vec![run[0], run[run.len() - 1]]
        } else {
            select(run, limit)
        };
        out.extend(
            keep.into_iter()
                .enumerate()
                .map(|(offset, sample)| GapPoint {
                    sample,
                    break_before: index > 0 && offset == 0,
                }),
        );
    }
    Ok(out)
}
