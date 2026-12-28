use crate::budget::{Budget, BudgetError, Reservation, DEFAULT_BUFFER_BYTES};
use crate::checkpoint::{self, CheckpointError};
use crate::reservations::SeriesBuffer;
use blackbox_wal::{
    AppendError, AppendIo, RepairIo, Sample, SeriesId, StorageError, WalAppender, WalHeader,
};
use std::{collections::HashMap, io, sync::Arc};

/// A sample could not be admitted to the head or durably logged.
#[derive(Debug, PartialEq, Eq)]
pub enum HeadError {
    SeriesFull,
    TooManySeries,
    AllocationFailed,
    Budget(BudgetError),
    Wal(AppendError),
}

/// Durable state could not be restored into a head.
#[derive(Debug, PartialEq, Eq)]
pub enum RestoreError {
    Segment(blackbox_segment::footer::SegmentError),
    Wal(StorageError),
    Head(HeadError),
    Checkpoint(CheckpointError),
    /// The retired marker of a supplied file could not be read.
    Marker {
        path: std::path::PathBuf,
        kind: std::io::ErrorKind,
    },
    /// The replaces list of a supplied file could not be read.
    Replaces {
        path: std::path::PathBuf,
        kind: std::io::ErrorKind,
    },
}

/// Bounded per-series buffers for samples acknowledged during ingestion.
///
/// The head starts empty and retains each series' last acknowledged timestamp
/// across WAL rotation. The WAL appender also checks ordering within its WAL.
#[derive(Clone)]
pub struct Head {
    budget: Budget,
    samples: HashMap<SeriesId, SeriesHead>,
    max_series: usize,
    samples_per_series: usize,
}

#[derive(Clone)]
struct SeriesHead {
    samples: Arc<SeriesBuffer>,
    last_ns: i64,
}

/// Allows 256 active series with up to 2048 samples each.
impl Default for Head {
    fn default() -> Self {
        Self::new(256, 2048)
    }
}

impl Head {
    /// Creates an empty head with independent series and per-series sample limits.
    ///
    /// A zero limit disables admission.
    pub fn new(max_series: usize, samples_per_series: usize) -> Self {
        Self::with_buffer_limit(max_series, samples_per_series, DEFAULT_BUFFER_BYTES)
    }

    /// Creates an empty head with a shared byte ceiling for ingestion buffers.
    ///
    /// A series reserves its full sample capacity on the first append in each
    /// generation. Head clones share the reservation until a write copies a
    /// buffer. Both buffers count while both are live, including when an older
    /// snapshot pins a retired generation. Pending engine publications also
    /// share this ceiling. It excludes published archives, map entries,
    /// allocator overhead, WAL storage, and query results.
    pub fn with_buffer_limit(
        max_series: usize,
        samples_per_series: usize,
        buffer_bytes: usize,
    ) -> Self {
        Self {
            budget: Budget::new(buffer_bytes),
            samples: HashMap::new(),
            max_series,
            samples_per_series,
        }
    }

    /// Replaces the head contents with the timestamp frontiers of sealed images.
    ///
    /// Each sealed series counts toward the series limit and keeps no samples
    /// in the head.
    pub fn restored(mut self, sealed: &[Vec<u8>]) -> Result<Self, RestoreError> {
        self.samples.clear();
        for image in sealed {
            let segment = blackbox_segment::footer::SegmentView::open(image)
                .map_err(RestoreError::Segment)?;
            for entry in segment.directory().entries() {
                let series = SeriesId(entry.series_id.0);
                if !self.samples.contains_key(&series) && self.samples.len() == self.max_series {
                    return Err(RestoreError::Head(HeadError::TooManySeries));
                }
                self.samples
                    .try_reserve(1)
                    .map_err(|_| RestoreError::Head(HeadError::AllocationFailed))?;
                let head = self.samples.entry(series).or_insert_with(|| SeriesHead {
                    samples: Arc::default(),
                    last_ns: entry.max_t_ns,
                });
                head.last_ns = head.last_ns.max(entry.max_t_ns);
            }
        }
        Ok(self)
    }

    /// Adds WAL records under the limits and ordering rule of [`Self::append`].
    ///
    /// The WAL must have a repaired tail. Records covered by a committed seal
    /// mark are skipped; all others must be unsealed. A log that ends with an
    /// unresolved seal is refused.
    pub fn replayed(self, wal: &[u8]) -> Result<Self, RestoreError> {
        WalHeader::decode(wal).map_err(RestoreError::Wal)?;
        let log = checkpoint::scan(wal)?;
        if let Some((.., offset)) = log.open {
            let open = CheckpointError::OpenSeal { offset };
            return Err(RestoreError::Checkpoint(open));
        }
        self.replay(&log.unsealed)
    }

    pub(crate) fn replay(mut self, records: &[(SeriesId, Sample)]) -> Result<Self, RestoreError> {
        let header = WalHeader {
            flags: 0,
            created_ns: 0,
        }
        .encode();
        let mut sink = Replayed(&header);
        let mut appender = WalAppender::open(&mut sink)
            .map_err(|error| RestoreError::Head(HeadError::Wal(error)))?;
        for &(series, sample) in records {
            self.append(&mut appender, series, sample)
                .map_err(RestoreError::Head)?;
        }
        Ok(self)
    }

    /// Returns reserved ingestion bytes across this head and its live clones.
    pub fn reserved_buffer_bytes(&self) -> usize {
        self.budget.used()
    }

    /// Returns the samples acknowledged for this series in append order.
    pub fn samples(&self, series: SeriesId) -> &[Sample] {
        self.samples
            .get(&series)
            .map_or(&[], |head| head.samples.samples.as_slice())
    }

    /// Returns the timestamp that [`Self::append`] compares the next sample of
    /// this series with, or `None` if the head has no entry for the series.
    ///
    /// The value remains after a seal, when the head keeps no samples.
    pub fn last_timestamp(&self, series: SeriesId) -> Option<i64> {
        self.samples.get(&series).map(|head| head.last_ns)
    }

    /// Returns how many more series this head can create an entry for.
    pub fn free_series(&self) -> usize {
        self.max_series.saturating_sub(self.samples.len())
    }

    /// Returns the number of samples at which a series is full.
    pub fn samples_per_series(&self) -> usize {
        self.samples_per_series
    }

    /// Returns the sample count of a series, or `None` if it has no entry.
    pub fn held(&self, series: SeriesId) -> Option<usize> {
        self.samples
            .get(&series)
            .map(|head| head.samples.samples.len())
    }

    pub(crate) fn has_timestamp_in(&self, start_ns: i64, end_ns: i64) -> bool {
        self.samples.values().any(|series| {
            series
                .samples
                .samples
                .iter()
                .any(|sample| start_ns <= sample.t_ns && sample.t_ns <= end_ns)
        })
    }

    /// Reserves head capacity, appends and syncs through the WAL, then publishes.
    ///
    /// A head can continue with a rotated WAL. Callers must preserve the
    /// durability of acknowledged records and the sequence of WAL generations.
    /// After an I/O error, follow the WAL recovery contract before retrying
    /// with a new appender.
    /// A complete failed frame may survive recovery, so callers should resolve
    /// its durable status before retrying.
    pub fn append<B: AppendIo + ?Sized>(
        &mut self,
        wal: &mut WalAppender<'_, B>,
        series: SeriesId,
        sample: Sample,
    ) -> Result<(), HeadError> {
        if self.samples(series).len() == self.samples_per_series {
            return Err(HeadError::SeriesFull);
        }
        if let Some(last_ns) = self.samples.get(&series).map(|head| head.last_ns) {
            if sample.t_ns < last_ns {
                return Err(HeadError::Wal(AppendError::Storage(
                    StorageError::OutOfOrderTimestamp {
                        series,
                        prev_ns: last_ns,
                        got_ns: sample.t_ns,
                    },
                )));
            }
        }
        if let Some(head) = self.samples.get_mut(&series) {
            SeriesBuffer::append(
                &mut head.samples,
                &self.budget,
                self.samples_per_series,
                wal,
                series,
                sample,
            )?;
            head.last_ns = sample.t_ns;
        } else {
            if self.samples.len() == self.max_series {
                return Err(HeadError::TooManySeries);
            }
            self.samples
                .try_reserve(1)
                .map_err(|_| HeadError::AllocationFailed)?;
            let mut samples = Arc::default();
            SeriesBuffer::append(
                &mut samples,
                &self.budget,
                self.samples_per_series,
                wal,
                series,
                sample,
            )?;
            self.samples.insert(
                series,
                SeriesHead {
                    samples,
                    last_ns: sample.t_ns,
                },
            );
        }
        Ok(())
    }
}

/// Stands in for the WAL while replaying records that are already durable.
struct Replayed<'a>(&'a [u8]);

impl RepairIo for Replayed<'_> {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.to_vec())
    }

    fn truncate(&mut self, _: u64) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl AppendIo for Replayed<'_> {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        Ok(bytes.len())
    }
}

impl Head {
    pub(crate) fn reserve_image(&self, capacity: usize) -> Result<Reservation, BudgetError> {
        self.budget.reserve(capacity)
    }

    pub(crate) fn compact(&mut self) {
        for buffer in self.samples.values_mut() {
            if let Some(samples) = Arc::get_mut(&mut buffer.samples) {
                samples.compact();
            }
        }
    }

    pub(crate) fn retired(&self) -> Self {
        let mut head = Self {
            budget: self.budget.clone(),
            samples: HashMap::new(),
            max_series: self.max_series,
            samples_per_series: self.samples_per_series,
        };
        head.samples
            .extend(self.samples.iter().map(|(&series, head)| {
                (
                    series,
                    SeriesHead {
                        samples: Arc::default(),
                        last_ns: head.last_ns,
                    },
                )
            }));
        head
    }

    /// The number of samples in all series.
    pub(crate) fn sample_total(&self) -> usize {
        let series = self.samples.values();
        series.map(|head| head.samples.samples.len()).sum()
    }

    /// Check that an image contains exactly the active samples, in series order.
    pub(crate) fn matches_segment(
        &self,
        image: &[u8],
    ) -> Result<bool, blackbox_segment::footer::SegmentError> {
        use blackbox_segment::{
            blocks::SeriesId as SegmentSeries, footer::SegmentView, views::IndexedSegmentView,
        };

        let segment = SegmentView::open(image)?;
        let count: u64 = segment
            .directory()
            .entries()
            .iter()
            .map(|entry| u64::from(entry.sample_count))
            .sum();
        let active = self.sample_total() as u64;
        if active == 0 || count != active {
            return Ok(false);
        }

        let indexed = IndexedSegmentView::open(image)?;
        for (&series, head) in &self.samples {
            let mut expected = head.samples.samples.iter();
            let Ok(samples) = indexed.scan_series(SegmentSeries(series.0), i64::MIN, i64::MAX)
            else {
                return Ok(false);
            };
            for sample in samples {
                let sample = sample?;
                if !expected.next().is_some_and(|sample_in_head| {
                    sample.t_ns == sample_in_head.t_ns
                        && sample.value.to_bits() == sample_in_head.value.to_bits()
                }) {
                    return Ok(false);
                }
            }
            if expected.next().is_some() {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::Snapshot;

    #[test]
    fn the_last_timestamp_survives_a_seal() {
        let sample = Sample {
            t_ns: 5,
            value: 0.0,
        };
        let head = Head::new(2, 4).replay(&[(SeriesId(7), sample)]).unwrap();
        assert_eq!(head.last_timestamp(SeriesId(7)), Some(5));
        assert_eq!(head.last_timestamp(SeriesId(8)), None);

        let retired = head.retired();
        assert!(retired.samples(SeriesId(7)).is_empty());
        assert_eq!(retired.last_timestamp(SeriesId(7)), Some(5));

        let snapshot = Snapshot {
            head: Arc::new(retired),
            sealed: Arc::default(),
            tombstones: Arc::default(),
        };
        assert_eq!(snapshot.last_timestamp(SeriesId(7)), Some(5));
    }

    #[test]
    fn head_limits_count_entries_without_samples() {
        let sample = Sample {
            t_ns: 5,
            value: 0.0,
        };
        let head = Head::new(2, 4).replay(&[(SeriesId(7), sample)]).unwrap();
        let retired = head.retired();
        for (head, held) in [(&head, 1), (&retired, 0)] {
            assert_eq!(head.free_series(), 1);
            assert_eq!(head.samples_per_series(), 4);
            assert_eq!(head.held(SeriesId(7)), Some(held));
            assert_eq!(head.held(SeriesId(8)), None);
        }

        let snapshot = Snapshot {
            head: Arc::new(retired),
            sealed: Arc::default(),
            tombstones: Arc::default(),
        };
        assert_eq!(snapshot.free_series(), 1);
        assert_eq!(snapshot.samples_per_series(), 4);
        assert_eq!(snapshot.held(SeriesId(7)), Some(0));
        assert_eq!(snapshot.held(SeriesId(8)), None);
    }
}
