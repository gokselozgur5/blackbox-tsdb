//! Largest-triangle-three-buckets downsampling of irregular traces.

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
