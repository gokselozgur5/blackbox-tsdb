use crate::{AppendError, AppendIo, Sample, SeriesId, WalAppender};
use std::num::NonZeroUsize;
/// A failure to submit or flush a group commit.
#[derive(Debug, PartialEq, Eq)]
pub enum GroupError {
    Append(AppendError),
    Full,
}

/// An exclusive WAL session with bounded, explicitly flushed batches.
pub struct WalGroup<'a, B: ?Sized> {
    appender: WalAppender<'a, B>,
    bytes: Vec<u8>,
    pending: usize,
    capacity: NonZeroUsize,
}

impl<'a, B: AppendIo + ?Sized> WalGroup<'a, B> {
    pub fn open(backend: &'a mut B, capacity: NonZeroUsize) -> Result<Self, AppendError> {
        Ok(Self {
            appender: WalAppender::open(backend)?,
            bytes: Vec::new(),
            pending: 0,
            capacity,
        })
    }

    pub fn enqueue(&mut self, series: SeriesId, sample: Sample) -> Result<(), GroupError> {
        if self.pending == self.capacity.get() {
            return Err(GroupError::Full);
        }
        self.appender
            .stage(&mut self.bytes, series, sample)
            .map_err(GroupError::Append)?;
        self.pending += 1;
        Ok(())
    }

    pub fn flush(&mut self) -> Result<bool, GroupError> {
        if self.pending == 0 {
            return Ok(false);
        }
        let result = self.appender.persist(&self.bytes);
        self.bytes.clear();
        self.pending = 0;
        result.map(|()| true).map_err(GroupError::Append)
    }
}
