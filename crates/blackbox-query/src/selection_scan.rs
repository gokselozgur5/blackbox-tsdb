//! Scan a timestamp range over a resolved series selection.

use blackbox_segment::{
    blocks::{Sample, SeriesId},
    prune::PruneError,
    views::{IndexedSegmentView, SegmentError},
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
    images: Vec<&'a [u8]>,
    series: Vec<SeriesId>,
    start_ns: i64,
    end_ns: i64,
    segment: usize,
    series_index: usize,
    pending: std::vec::IntoIter<Result<SelectedSample, SelectionScanError>>,
}

impl Iterator for SelectionScan<'_> {
    type Item = Result<SelectedSample, SelectionScanError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(item) = self.pending.next() {
                return Some(item);
            }
            if !self.load_next_batch() {
                return None;
            }
        }
    }
}

impl SelectionScan<'_> {
    fn load_next_batch(&mut self) -> bool {
        while self.segment < self.images.len() {
            if self.series_index >= self.series.len() {
                self.segment += 1;
                self.series_index = 0;
                continue;
            }
            let series = self.series[self.series_index];
            self.series_index += 1;
            let view = match IndexedSegmentView::open(self.images[self.segment]) {
                Ok(view) => view,
                Err(error) => {
                    self.fail(SelectionScanError::Segment(error));
                    return true;
                }
            };
            let scan = match view.scan_series(series, self.start_ns, self.end_ns) {
                Ok(scan) => scan,
                Err(error) => {
                    self.fail(SelectionScanError::Range(error));
                    return true;
                }
            };
            let batch: Vec<_> = scan
                .map(|item| {
                    item.map(|sample| (series, sample))
                        .map_err(SelectionScanError::Segment)
                })
                .collect();
            if batch.is_empty() {
                continue;
            }
            self.pending = batch.into_iter();
            return true;
        }
        false
    }

    fn fail(&mut self, error: SelectionScanError) {
        self.pending = vec![Err(error)].into_iter();
        self.segment = self.images.len();
    }
}

/// Scan an inclusive timestamp range over a resolved series selection.
///
/// `selection` is the series set already resolved by the engine. Unrelated
/// series are skipped. An empty selection yields an empty iterator without
/// opening segment data blocks. Segments are visited in caller order, and
/// selected series are visited in ascending identifier order.
pub fn scan_selection<'a>(
    segments: &[&'a [u8]],
    selection: &[SeriesId],
    start_ns: i64,
    end_ns: i64,
) -> Result<SelectionScan<'a>, SelectionScanError> {
    if start_ns > end_ns {
        return Err(SelectionScanError::Range(PruneError::ReversedBounds {
            start_ns,
            end_ns,
        }));
    }
    let mut series = selection.to_vec();
    series.sort_unstable();
    series.dedup();
    let images = if series.is_empty() {
        Vec::new()
    } else {
        segments.to_vec()
    };
    Ok(SelectionScan {
        images,
        series,
        start_ns,
        end_ns,
        segment: 0,
        series_index: 0,
        pending: Vec::new().into_iter(),
    })
}
