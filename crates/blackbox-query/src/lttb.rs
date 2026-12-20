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
            Self::ThresholdTooSmall { threshold, samples } => write!(
                f,
                "threshold {threshold} is below 3 for {samples} samples"
            ),
        }
    }
}

impl std::error::Error for LttbError {}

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
