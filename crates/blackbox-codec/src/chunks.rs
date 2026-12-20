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

impl std::fmt::Display for ChunkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timestamp(error) => error.fmt(f),
            Self::Value(error) => error.fmt(f),
            Self::CountMismatch { timestamps, values } => write!(
                f,
                "timestamp column count {timestamps} differs from value column count {values}"
            ),
        }
    }
}

impl std::error::Error for ChunkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Timestamp(error) => Some(error),
            Self::Value(error) => Some(error),
            Self::CountMismatch { .. } => None,
        }
    }
}
