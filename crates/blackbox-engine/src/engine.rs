use crate::{
    head::{Head, HeadError},
    snapshot::Snapshot,
};
use blackbox_wal::{AppendIo, Sample, SeriesId, WalAppender};
use std::sync::{Arc, Mutex};

/// In-process coordination for WAL-backed ingestion and point-in-time reads.
pub struct Engine {
    state: Mutex<Arc<Head>>,
}

impl Engine {
    /// Take ownership of the head containing the current acknowledged samples.
    pub fn new(head: Head) -> Self {
        Self {
            state: Mutex::new(Arc::new(head)),
        }
    }

    /// Pin the current view so later writes cannot change it.
    pub fn snapshot(&self) -> Result<Snapshot, EngineError> {
        let head = self.state.lock().map_err(|_| EngineError::Poisoned)?;
        Ok(Snapshot {
            head: Arc::clone(&head),
        })
    }

    /// Durably append a sample before making it visible to subsequent snapshots.
    pub fn append<B: AppendIo + ?Sized>(
        &self,
        wal: &mut WalAppender<'_, B>,
        series: SeriesId,
        sample: Sample,
    ) -> Result<(), EngineError> {
        let mut head = self.state.lock().map_err(|_| EngineError::Poisoned)?;
        Arc::make_mut(&mut head)
            .append(wal, series, sample)
            .map_err(EngineError::Append)
    }
}

/// An engine operation could not complete.
#[derive(Debug)]
pub enum EngineError {
    Poisoned,
    Append(HeadError),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Poisoned => f.write_str("engine lock poisoned"),
            Self::Append(error) => write!(f, "head append failed: {error:?}"),
        }
    }
}

impl std::error::Error for EngineError {}
