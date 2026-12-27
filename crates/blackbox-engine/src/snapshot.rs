use crate::head::Head;
use blackbox_segment::{
    blocks::SeriesId as SegmentSeries, footer::SegmentError, prune::PruneError,
    views::IndexedSegmentView,
};
use blackbox_wal::{Sample, SeriesId};
use std::{path::PathBuf, sync::Arc};

pub(crate) struct PublishedSegment {
    pub(crate) level: u32,
    pub(crate) image: Vec<u8>,
    /// Destination registered for retention.
    pub(crate) path: Option<PathBuf>,
    /// Destination reserved by a generic file publication.
    pub(crate) storage_path: Option<PathBuf>,
}

/// A pinned view of acknowledged samples at one instant.
#[derive(Clone)]
pub struct Snapshot {
    pub(crate) head: Arc<Head>,
    pub(crate) sealed: Arc<Vec<Arc<PublishedSegment>>>,
    pub(crate) tombstones: Arc<Vec<crate::tombstone::Marker>>,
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
        let mut result = Vec::new();
        for segment in self.sealed.iter() {
            let segment = IndexedSegmentView::open(&segment.image).map_err(ScanError::Segment)?;
            let samples = segment
                .scan_series(SegmentSeries(series.0), start_ns, end_ns)
                .map_err(ScanError::Range)?;
            for sample in samples {
                let sample = sample.map_err(ScanError::Segment)?;
                if crate::tombstone::covers(&self.tombstones, sample.t_ns) {
                    continue;
                }
                result.push(Sample {
                    t_ns: sample.t_ns,
                    value: sample.value,
                });
            }
        }
        result.extend(
            head[start..end]
                .iter()
                .copied()
                .filter(|sample| !crate::tombstone::covers(&self.tombstones, sample.t_ns)),
        );
        Ok(result)
    }

    /// Deletion ranges visible to this snapshot, in publication order.
    pub fn deletion_ranges(&self) -> Vec<crate::tombstone::TimeRange> {
        self.tombstones.iter().map(|marker| marker.range).collect()
    }

    /// The timestamp the head of this snapshot enforces for a series: an append
    /// to that head refuses an older sample. `None` if the head has no entry.
    pub fn last_timestamp(&self, series: SeriesId) -> Option<i64> {
        self.head.last_timestamp(series)
    }

    /// Returns [`Head::free_series`] of this snapshot's head.
    pub fn free_series(&self) -> usize {
        self.head.free_series()
    }

    /// Returns [`Head::samples_per_series`] of this snapshot's head.
    pub fn samples_per_series(&self) -> usize {
        self.head.samples_per_series()
    }

    /// Returns [`Head::held`] of this snapshot's head.
    pub fn held(&self, series: SeriesId) -> Option<usize> {
        self.head.held(series)
    }

    pub(crate) fn overlaps_live_data(
        &self,
        range: crate::tombstone::TimeRange,
    ) -> Result<bool, SegmentError> {
        if self.head.has_timestamp_in(range.start_ns, range.end_ns) {
            return Ok(true);
        }
        for segment in self.sealed.iter() {
            let samples = crate::rewrite::read_samples(&segment.image)?;
            if samples
                .values()
                .flatten()
                .any(|(t_ns, _)| range.contains(*t_ns))
            {
                return Ok(true);
            }
        }
        Ok(false)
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
            Self::Range(error) => std::fmt::Display::fmt(error, f),
            Self::Segment(error) => std::fmt::Display::fmt(error, f),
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
