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
            let batch = match series_batch(&view, series, self.start_ns, self.end_ns) {
                Ok(batch) => batch,
                Err(error) => {
                    self.fail(SelectionScanError::Range(error));
                    return true;
                }
            };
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

/// Collect one series of one segment in time order, with errors in place.
fn series_batch(
    view: &IndexedSegmentView<'_>,
    series: SeriesId,
    start_ns: i64,
    end_ns: i64,
) -> Result<Vec<Result<SelectedSample, SelectionScanError>>, PruneError> {
    let row = |sample| Ok((series, sample));
    let mut samples = Vec::new();
    for block in view.scan_series_blocks(series, start_ns, end_ns)? {
        let Ok(block) = block else {
            // Only the merging scan knows where an error belongs among
            // overlapping blocks, so a damaged series is read again with it.
            let scan = view.scan_series(series, start_ns, end_ns)?;
            return Ok(scan
                .map(|item| item.map_or_else(|e| Err(SelectionScanError::Segment(e)), row))
                .collect());
        };
        samples.extend(block);
    }
    // Stable, so equal timestamps of overlapping blocks keep directory order.
    samples.sort_by_key(|sample| sample.t_ns);
    Ok(samples.into_iter().map(row).collect())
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
