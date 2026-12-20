use crate::{UndeltaError, UnwindowError};

/// An error returned when synchronized columns cannot be decoded.
#[derive(Debug, PartialEq, Eq)]
pub enum ChunkError {
    /// The timestamp column could not be decoded.
    Timestamp(UndeltaError),
    /// The value column could not be decoded.
    Value(UnwindowError),
    /// The columns produced different sample counts.
    CountMismatch {
        /// Decoded timestamp count.
        timestamps: usize,
        /// Decoded value count.
        values: usize,
    },
}

impl From<UndeltaError> for ChunkError {
    fn from(error: UndeltaError) -> Self {
        Self::Timestamp(error)
    }
}

impl From<UnwindowError> for ChunkError {
    fn from(error: UnwindowError) -> Self {
        Self::Value(error)
    }
}
