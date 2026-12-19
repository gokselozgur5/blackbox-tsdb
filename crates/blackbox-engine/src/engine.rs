use crate::{
    budget::BudgetError,
    head::{Head, HeadError},
    seal::{seal, SealError, SealStorage},
    snapshot::{PublishedSegment, Snapshot},
};
use blackbox_wal::{AppendIo, Sample, SeriesId, WalAppender};
use std::sync::{Arc, Mutex};

/// In-process coordination for WAL-backed ingestion and point-in-time reads.
pub struct Engine {
    state: Mutex<Snapshot>,
    writer: Mutex<()>,
}

impl Engine {
    /// Take ownership of the head containing the current acknowledged samples.
    pub fn new(head: Head) -> Self {
        Self {
            state: Mutex::new(Snapshot {
                head: Arc::new(head),
                sealed: Arc::default(),
            }),
            writer: Mutex::new(()),
        }
    }

    /// Pin the current view so later writes cannot change it.
    pub fn snapshot(&self) -> Result<Snapshot, EngineError> {
        let state = self.state.lock().map_err(|_| EngineError::Poisoned)?;
        Ok(state.clone())
    }

    /// Durably append a sample before making it visible to subsequent snapshots.
    pub fn append<B: AppendIo + ?Sized>(
        &self,
        wal: &mut WalAppender<'_, B>,
        series: SeriesId,
        sample: Sample,
    ) -> Result<(), EngineError> {
        let _writer = self.writer.lock().map_err(|_| EngineError::Poisoned)?;
        let mut state = self.state.lock().map_err(|_| EngineError::Poisoned)?;
        Arc::make_mut(&mut state.head)
            .append(wal, series, sample)
            .map_err(EngineError::Append)
    }

    /// Publish the active generation to its own stable segment destination.
    ///
    /// Serialize access to the destination and retry a failed publication with
    /// the same image before appending again. WAL rotation remains caller-owned.
    /// The engine takes ownership of the image and reserves its capacity before
    /// storage access. After successful publication, snapshots share the same
    /// allocation as an archive outside the ingestion budget.
    ///
    /// Under budget pressure, sealing can reclaim unused sample capacity from
    /// buffers owned exclusively by the active head. Callers must leave enough
    /// headroom for the image capacity and the remaining live buffers to fit
    /// together, including any buffers pinned by readers.
    pub fn seal(&self, storage: &mut impl SealStorage, image: Vec<u8>) -> Result<(), EngineError> {
        let _writer = self.writer.lock().map_err(|_| EngineError::Poisoned)?;
        let mut state = self.state.lock().map_err(|_| EngineError::Poisoned)?;
        if !state
            .head
            .matches_segment(&image)
            .map_err(|error| EngineError::Seal(SealError::InvalidImage(error)))?
        {
            return Err(EngineError::HeadMismatch);
        }
        let _pending = state
            .head
            .reserve_image(image.capacity())
            .or_else(|error| {
                let head = Arc::get_mut(&mut state.head).ok_or(error)?;
                head.compact();
                head.reserve_image(image.capacity())
            })
            .map_err(EngineError::Budget)?;
        let mut next = state.clone();
        drop(state);
        let segment = Arc::new(PublishedSegment { image, path: None });
        Arc::make_mut(&mut next.sealed).push(Arc::clone(&segment));
        next.head = Arc::new(next.head.retired());
        seal(storage, &segment.image, || {
            *self.state.lock().map_err(|_| EngineError::Poisoned)? = next;
            Ok(())
        })
        .map_err(EngineError::Seal)?
    }
}

/// An engine operation could not complete.
#[derive(Debug)]
pub enum EngineError {
    Poisoned,
    Append(HeadError),
    Seal(SealError),
    Budget(BudgetError),
    HeadMismatch,
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Budget(error) => write!(f, "seal image reservation failed: {error}"),
            Self::Seal(error) => write!(f, "seal failed: {error}"),
            Self::HeadMismatch => f.write_str("segment does not match the active head"),
            Self::Poisoned => f.write_str("engine lock poisoned"),
            Self::Append(error) => write!(f, "head append failed: {error:?}"),
        }
    }
}

impl std::error::Error for EngineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Seal(error) => Some(error),
            Self::Budget(error) => Some(error),
            _ => None,
        }
    }
}
