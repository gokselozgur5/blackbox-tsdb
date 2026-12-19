use blackbox_wal::{AppendError, AppendIo, Sample, SeriesId, WalAppender};
use std::collections::HashMap;

#[derive(Debug, PartialEq, Eq)]
pub enum HeadError {
    SeriesFull,
    Wal(AppendError),
}

#[derive(Default)]
pub struct Head {
    samples: HashMap<SeriesId, Vec<Sample>>,
}

impl Head {
    pub fn append<B: AppendIo + ?Sized>(
        &mut self,
        wal: &mut WalAppender<'_, B>,
        series: SeriesId,
        sample: Sample,
    ) -> Result<(), HeadError> {
        let samples = self.samples.entry(series).or_default();
        if samples.len() == 4096 {
            return Err(HeadError::SeriesFull);
        }
        samples.reserve(1);
        wal.append(series, sample).map_err(HeadError::Wal)?;
        samples.push(sample);
        Ok(())
    }
}
