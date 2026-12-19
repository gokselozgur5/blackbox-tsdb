use crate::StorageError;

/// An error returned when a timestamp record cannot be decoded.
#[derive(Debug, PartialEq, Eq)]
pub enum UndeltaError {
    /// A field extends beyond the logical end of the input.
    Read(StorageError),
    /// A reconstructed delta or timestamp exceeds the signed 64-bit range.
    ArithmeticOverflow,
    /// The reconstructed timestamp precedes the previous timestamp.
    OutOfOrderTimestamp,
}

impl From<StorageError> for UndeltaError {
    fn from(error: StorageError) -> Self {
        Self::Read(error)
    }
}

impl std::fmt::Display for UndeltaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(error) => error.fmt(f),
            Self::ArithmeticOverflow => f.write_str("timestamp reconstruction exceeds i64"),
            Self::OutOfOrderTimestamp => f.write_str("timestamp precedes the previous timestamp"),
        }
    }
}

impl std::error::Error for UndeltaError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(error) => Some(error),
            _ => None,
        }
    }
}
