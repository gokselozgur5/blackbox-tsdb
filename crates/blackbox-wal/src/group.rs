use crate::{AppendError, AppendIo, Sample, SeriesId, WalAppender};
use std::{
    num::NonZeroUsize,
    sync::{Arc, OnceLock},
};

/// A failure to submit or flush a group commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupError {
    Append(Arc<AppendError>),
    Cancelled,
    Full,
}

/// The outcome of a submitted sample, shared with the other samples in its batch.
#[derive(Debug)]
#[must_use]
pub struct GroupTicket(Arc<OnceLock<Result<(), GroupError>>>);

impl GroupTicket {
    /// Returns `None` while pending and `Some(Ok(()))` only after a successful sync.
    pub fn outcome(&self) -> Option<&Result<(), GroupError>> {
        self.0.get()
    }
}

/// An exclusive WAL session with bounded, explicitly flushed batches.
pub struct WalGroup<'a, B: ?Sized> {
    appender: WalAppender<'a, B>,
    bytes: Vec<u8>,
    pending: usize,
    outcome: Arc<OnceLock<Result<(), GroupError>>>,
    capacity: NonZeroUsize,
}

impl<'a, B: AppendIo + ?Sized> WalGroup<'a, B> {
    pub fn open(backend: &'a mut B, capacity: NonZeroUsize) -> Result<Self, AppendError> {
        Ok(Self {
            appender: WalAppender::open(backend)?,
            bytes: Vec::new(),
            pending: 0,
            outcome: Arc::default(),
            capacity,
        })
    }

    pub fn enqueue(&mut self, series: SeriesId, sample: Sample) -> Result<GroupTicket, GroupError> {
        if self.pending == self.capacity.get() {
            return Err(GroupError::Full);
        }
        self.appender
            .stage(&mut self.bytes, series, sample)
            .map_err(|error| GroupError::Append(Arc::new(error)))?;
        self.pending += 1;
        Ok(GroupTicket(Arc::clone(&self.outcome)))
    }

    pub fn flush(&mut self) -> Result<bool, GroupError> {
        if self.pending == 0 {
            return Ok(false);
        }
        let result = self
            .appender
            .persist(&self.bytes)
            .map_err(|error| GroupError::Append(Arc::new(error)));
        self.bytes.clear();
        self.pending = 0;
        let outcome = std::mem::take(&mut self.outcome);
        let _ = outcome.set(result.clone());
        result.map(|()| true)
    }
}

impl<B: ?Sized> Drop for WalGroup<'_, B> {
    fn drop(&mut self) {
        if self.pending != 0 {
            let _ = self.outcome.set(Err(GroupError::Cancelled));
        }
    }
}
