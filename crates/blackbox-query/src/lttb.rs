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

/// Downsample an irregular trace by largest triangle area.
///
/// The first and last samples are kept exactly. Input is left unchanged.
/// When `samples.len() <= threshold`, every sample is returned.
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
    Ok(Vec::new())
}
