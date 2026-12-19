use crate::head::Head;
use blackbox_segment::{footer::SegmentError, prune::PruneError};
use blackbox_wal::{Sample, SeriesId};
use std::sync::Arc;

/// A pinned view of acknowledged samples at one instant.
#[derive(Clone)]
pub struct Snapshot {
    pub(crate) head: Arc<Head>,
}

impl Snapshot {
    /// Read one series in acknowledgment order, including both endpoints.
    pub fn scan(
        &self,
        series: SeriesId,
        start_ns: i64,
        end_ns: i64,
    ) -> Result<Vec<Sample>, ScanError> {
        if start_ns > end_ns {
            return Err(ScanError::Range(PruneError::ReversedBounds {
                start_ns,
                end_ns,
            }));
        }
        let head = self.head.samples(series);
        let start = head.partition_point(|sample| sample.t_ns < start_ns);
        let end = head.partition_point(|sample| sample.t_ns <= end_ns);
        Ok(head[start..end].to_vec())
    }
}

/// A snapshot range could not be read.
#[derive(Debug)]
pub enum ScanError {
    Range(PruneError),
    Segment(SegmentError),
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Range(error) => error.fmt(f),
            Self::Segment(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ScanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Range(error) => Some(error),
            Self::Segment(error) => Some(error),
        }
    }
}
