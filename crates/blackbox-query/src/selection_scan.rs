//! Scan a timestamp range over a resolved series selection.

use blackbox_segment::{
    blocks::{Sample, SeriesId},
    prune::PruneError,
    views::SegmentError,
};

/// One selected series sample.
pub type SelectedSample = (SeriesId, Sample);

/// A selection scan could not be started or continued.
#[derive(Debug, PartialEq, Eq)]
pub enum SelectionScanError {
    /// The timestamp bounds are reversed.
    Range(PruneError),
    /// A sealed segment or selected block is invalid.
    Segment(SegmentError),
}

impl std::fmt::Display for SelectionScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Range(error) => std::fmt::Display::fmt(error, f),
            Self::Segment(error) => std::fmt::Display::fmt(error, f),
        }
    }
}

impl std::error::Error for SelectionScanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Range(error) => Some(error),
            Self::Segment(error) => Some(error),
        }
    }
}
