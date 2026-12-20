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

/// Iterator over samples from a resolved series selection.
pub struct SelectionScan<'a> {
    pending: std::vec::IntoIter<Result<SelectedSample, SelectionScanError>>,
    _marker: std::marker::PhantomData<&'a [u8]>,
}

impl Iterator for SelectionScan<'_> {
    type Item = Result<SelectedSample, SelectionScanError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.pending.next()
    }
}

/// Scan an inclusive timestamp range over a resolved series selection.
pub fn scan_selection<'a>(
    _segments: &[&'a [u8]],
    _selection: &[SeriesId],
    start_ns: i64,
    end_ns: i64,
) -> Result<SelectionScan<'a>, SelectionScanError> {
    if start_ns > end_ns {
        return Err(SelectionScanError::Range(PruneError::ReversedBounds {
            start_ns,
            end_ns,
        }));
    }
    Ok(SelectionScan {
        pending: Vec::new().into_iter(),
        _marker: std::marker::PhantomData,
    })
}
