use crate::budget::{Budget, BudgetError, Reservation, DEFAULT_BUFFER_BYTES};
use crate::reservations::SeriesBuffer;
use blackbox_wal::{AppendError, AppendIo, Sample, SeriesId, StorageError, WalAppender};
use std::{collections::HashMap, sync::Arc};

/// A sample could not be admitted to the head or durably logged.
#[derive(Debug, PartialEq, Eq)]
pub enum HeadError {
    SeriesFull,
    TooManySeries,
    AllocationFailed,
    Budget(BudgetError),
    Wal(AppendError),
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
        let active: u64 = self
            .samples
            .values()
            .map(|head| head.samples.samples.len() as u64)
            .sum();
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
