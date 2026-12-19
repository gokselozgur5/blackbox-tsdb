use std::sync::{
    atomic::{AtomicUsize, Ordering::Relaxed},
    Arc,
};

/// Default ceiling for reserved ingestion buffers.
pub const DEFAULT_BUFFER_BYTES: usize = 16 * 1024 * 1024;

/// A buffer reservation could not be admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetError {
    SizeOverflow,
    LimitExceeded,
}

impl std::fmt::Display for BudgetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SizeOverflow => f.write_str("buffer reservation size overflowed"),
            Self::LimitExceeded => f.write_str("buffer budget exhausted"),
        }
    }
}

impl std::error::Error for BudgetError {}

#[derive(Clone)]
pub(crate) struct Budget {
    limit: usize,
    used: Arc<AtomicUsize>,
}

impl Budget {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit,
            used: Arc::default(),
        }
    }

    pub(crate) fn used(&self) -> usize {
        self.used.load(Relaxed)
    }
}

impl Budget {
    pub(crate) fn reserve(&self, bytes: usize) -> Result<Reservation, BudgetError> {
        let mut used = self.used();
        loop {
            let next = used.checked_add(bytes).ok_or(BudgetError::SizeOverflow)?;
            if next > self.limit {
                return Err(BudgetError::LimitExceeded);
            }
            match self
                .used
                .compare_exchange_weak(used, next, Relaxed, Relaxed)
            {
                Ok(_) => {
                    return Ok(Reservation {
                        used: Arc::clone(&self.used),
                        bytes,
                    });
                }
                Err(actual) => used = actual,
            }
        }
    }
}

pub(crate) struct Reservation {
    used: Arc<AtomicUsize>,
    bytes: usize,
}

impl Reservation {
    pub(crate) fn release(&mut self, bytes: usize) {
        self.bytes -= bytes;
        self.used.fetch_sub(bytes, Relaxed);
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Relaxed);
    }
}
