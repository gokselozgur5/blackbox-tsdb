use blackbox_wal::{AppendError, AppendIo, Sample, SeriesId, WalAppender};
use std::collections::HashMap;

#[derive(Debug, PartialEq, Eq)]
pub enum HeadError {
    SeriesFull,
    TooManySeries,
    AllocationFailed,
    Wal(AppendError),
}

pub struct Head {
    samples: HashMap<SeriesId, Vec<Sample>>,
    max_series: usize,
    samples_per_series: usize,
}

impl Default for Head {
    fn default() -> Self {
        Self::new(256, 2048)
    }
}

impl Head {
    pub fn new(max_series: usize, samples_per_series: usize) -> Self {
        Self {
            samples: HashMap::new(),
            max_series,
            samples_per_series,
        }
    }

    pub fn samples(&self, series: SeriesId) -> &[Sample] {
        self.samples.get(&series).map_or(&[], Vec::as_slice)
    }

    pub fn append<B: AppendIo + ?Sized>(
        &mut self,
        wal: &mut WalAppender<'_, B>,
        series: SeriesId,
        sample: Sample,
    ) -> Result<(), HeadError> {
        if self.samples(series).len() == self.samples_per_series {
            return Err(HeadError::SeriesFull);
        }
        if let Some(samples) = self.samples.get_mut(&series) {
            samples
                .try_reserve(1)
                .map_err(|_| HeadError::AllocationFailed)?;
            wal.append(series, sample).map_err(HeadError::Wal)?;
            samples.push(sample);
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
            self.samples.insert(series, samples);
        }
        Ok(())
    }
}
