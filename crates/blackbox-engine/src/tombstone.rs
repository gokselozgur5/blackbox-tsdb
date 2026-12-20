/// Inclusive timestamp span hidden by a deletion marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeRange {
    pub start_ns: i64,
    pub end_ns: i64,
}

impl TimeRange {
    /// Return whether the timestamp lies inside this inclusive span.
    pub fn contains(self, t_ns: i64) -> bool {
        self.start_ns <= t_ns && t_ns <= self.end_ns
    }
}

pub(crate) fn covers(ranges: &[TimeRange], t_ns: i64) -> bool {
    ranges.iter().copied().any(|range| range.contains(t_ns))
}

/// A deletion or tombstone reclamation could not complete.
#[derive(Debug)]
pub enum TombstoneError {
    Poisoned,
    ReversedBounds { start_ns: i64, end_ns: i64 },
    Segment(blackbox_segment::footer::SegmentError),
}

impl std::fmt::Display for TombstoneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Poisoned => f.write_str("engine lock poisoned"),
            Self::ReversedBounds { start_ns, end_ns } => {
                write!(f, "reversed deletion bounds: {start_ns}..={end_ns}")
            }
            Self::Segment(error) => write!(f, "invalid sealed segment: {error}"),
        }
    }
}

impl std::error::Error for TombstoneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Segment(error) => Some(error),
            _ => None,
        }
    }
}
