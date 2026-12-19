use blackbox_wal::{AppendError, AppendIo, Sample, SeriesId, StorageError, WalAppender};
use std::collections::HashMap;

/// A sample could not be admitted to the head or durably logged.
#[derive(Debug, PartialEq, Eq)]
pub enum HeadError {
    SeriesFull,
    TooManySeries,
    AllocationFailed,
    Wal(AppendError),
}

/// Bounded per-series buffers for samples acknowledged during ingestion.
///
/// The head starts empty and retains each series' last acknowledged timestamp
/// across WAL rotation. The WAL appender also checks ordering within its WAL.
#[derive(Clone)]
pub struct Head {
    samples: HashMap<SeriesId, SeriesHead>,
    max_series: usize,
    samples_per_series: usize,
}

#[derive(Clone)]
struct SeriesHead {
    samples: Vec<Sample>,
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
        Self {
            samples: HashMap::new(),
            max_series,
            samples_per_series,
        }
    }

    /// Returns the samples acknowledged for this series in append order.
    pub fn samples(&self, series: SeriesId) -> &[Sample] {
        self.samples
            .get(&series)
            .map_or(&[], |head| head.samples.as_slice())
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
        if let Some(head) = self.samples.get_mut(&series) {
            head.samples
                .try_reserve(1)
                .map_err(|_| HeadError::AllocationFailed)?;
            if sample.t_ns < head.last_ns {
                return Err(HeadError::Wal(AppendError::Storage(
                    StorageError::OutOfOrderTimestamp {
                        series,
                        prev_ns: head.last_ns,
                        got_ns: sample.t_ns,
                    },
                )));
            }
            wal.append(series, sample).map_err(HeadError::Wal)?;
            head.samples.push(sample);
            head.last_ns = sample.t_ns;
        } else {
            if self.samples.len() == self.max_series {
                return Err(HeadError::TooManySeries);
            }
            self.samples
                .try_reserve(1)
                .map_err(|_| HeadError::AllocationFailed)?;
            let mut samples = Vec::new();
            samples
                .try_reserve(1)
                .map_err(|_| HeadError::AllocationFailed)?;
            wal.append(series, sample).map_err(HeadError::Wal)?;
            samples.push(sample);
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
