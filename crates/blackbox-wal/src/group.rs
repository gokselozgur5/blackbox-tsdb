use crate::{AppendError, AppendIo, Sample, SeriesId, WalAppender};
use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::{Arc, OnceLock},
};

/// A failure to submit or flush a group commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupError {
    Append(Arc<AppendError>),
    Cancelled,
    Closed,
    Full,
    ClockRegressed { previous: u64, now: u64 },
    DeadlineOverflow,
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

/// An exclusive WAL session with bounded batches driven by caller-supplied monotonic nanoseconds.
///
/// Dropping the session cancels pending tickets and discards staged samples.
pub struct WalGroup<'a, B: ?Sized> {
    appender: WalAppender<'a, B>,
    bytes: Vec<u8>,
    pending: usize,
    outcome: Arc<OnceLock<Result<(), GroupError>>>,
    capacity: NonZeroUsize,
    max_delay_ns: NonZeroU64,
    byte_threshold: Option<NonZeroUsize>,
    last_now: u64,
    deadline: Option<u64>,
    closed: bool,
    failure: Option<GroupError>,
}

impl<'a, B: AppendIo + ?Sized> WalGroup<'a, B> {
    /// Opens an existing WAL and treats its validated length as the initial frontier.
    /// The caller must establish durability of the existing bytes before opening.
    pub fn open(
        backend: &'a mut B,
        capacity: NonZeroUsize,
        max_delay_ns: NonZeroU64,
    ) -> Result<Self, AppendError> {
        Ok(Self {
            appender: WalAppender::open(backend)?,
            bytes: Vec::new(),
            pending: 0,
            outcome: Arc::default(),
            capacity,
            max_delay_ns,
            byte_threshold: None,
            last_now: 0,
            deadline: None,
            closed: false,
            failure: None,
        })
    }

    /// Also flushes once the pending encoded frames reach `bytes`.
    ///
    /// The threshold is checked after each admitted sample, so a sample that
    /// reaches it is flushed before [`Self::enqueue`] returns. It does not
    /// limit the size of a frame.
    #[must_use]
    pub fn with_byte_threshold(mut self, bytes: NonZeroUsize) -> Self {
        self.byte_threshold = Some(bytes);
        self
    }

    /// Polls for an expired batch before admitting a new sample.
    /// Capacity is checked after polling. Rejected samples do not start a batch.
    /// A failed byte-threshold flush still returns the ticket, which holds the error.
    pub fn enqueue(
        &mut self,
        now: u64,
        series: SeriesId,
        sample: Sample,
    ) -> Result<GroupTicket, GroupError> {
        if self.closed {
            return Err(GroupError::Closed);
        }
        self.poll(now)?;
        if self.pending == self.capacity.get() {
            return Err(GroupError::Full);
        }
        let deadline = match self.deadline {
            Some(deadline) => deadline,
            None => now
                .checked_add(self.max_delay_ns.get())
                .ok_or(GroupError::DeadlineOverflow)?,
        };
        self.appender
            .stage(&mut self.bytes, series, sample)
            .map_err(|error| GroupError::Append(Arc::new(error)))?;
        self.pending += 1;
        self.deadline = Some(deadline);
        let ticket = GroupTicket(Arc::clone(&self.outcome));
        if self
            .byte_threshold
            .is_some_and(|limit| self.bytes.len() >= limit.get())
        {
            // The ticket and `failure` both carry a persistence error.
            let _ = self.flush();
        }
        Ok(ticket)
    }

    /// Returns the end offset of the last successfully synced batch or the opening length.
    pub fn durable_end(&self) -> usize {
        self.appender.durable_end()
    }

    /// Returns the pending batch deadline in caller-supplied nanoseconds.
    pub fn deadline(&self) -> Option<u64> {
        self.deadline
    }

    /// Flushes a due batch. Call this by the deadline even when there are no submissions.
    pub fn poll(&mut self, now: u64) -> Result<bool, GroupError> {
        if now < self.last_now {
            return Err(GroupError::ClockRegressed {
                previous: self.last_now,
                now,
            });
        }
        self.last_now = now;
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            return self.flush();
        }
        Ok(false)
    }

    /// Closes this writer and flushes any pending samples immediately.
    ///
    /// All later submissions return [`GroupError::Closed`], even if close fails.
    /// A previous batch persistence failure is returned unchanged. Repeated
    /// calls return the same result without performing I/O.
    pub fn close(&mut self) -> Result<(), GroupError> {
        if !self.closed {
            self.closed = true;
            return self.barrier();
        }
        self.failure.clone().map_or(Ok(()), Err)
    }

    /// Syncs pending samples and reports whether every submitted batch is durable.
    ///
    /// Unlike [`Self::flush`], an earlier batch failure is returned again, without
    /// I/O. Success resolves all earlier tickets and leaves the session open.
    pub fn barrier(&mut self) -> Result<(), GroupError> {
        self.flush()?;
        self.failure.clone().map_or(Ok(()), Err)
    }

    /// Flushes pending samples early with one sync. An empty batch performs no I/O.
    ///
    /// A write or sync failure poisons the session. Complete but unacknowledged
    /// records may survive and be visible when the WAL is reopened.
    pub fn flush(&mut self) -> Result<bool, GroupError> {
        if self.pending == 0 {
            return Ok(false);
        }
        let result = self
            .appender
            .persist(&self.bytes)
            .map_err(|error| GroupError::Append(Arc::new(error)));
        if let Err(error) = &result {
            self.failure = Some(error.clone());
        }
        self.bytes.clear();
        self.pending = 0;
        self.deadline = None;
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
