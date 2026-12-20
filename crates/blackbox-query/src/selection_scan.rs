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
