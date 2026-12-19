use crate::StorageError;

/// An error returned when a Gorilla XOR record cannot be decoded.
#[derive(Debug, PartialEq, Eq)]
pub enum UnwindowError {
    /// A field extends beyond the logical end of the input.
    Read(StorageError),
    /// A reuse record appeared before a fresh window.
    MissingWindow,
    /// The leading zero count and payload width exceed 64 bits in total.
    InvalidWindow { leading: u8, width: u8 },
}

impl From<StorageError> for UnwindowError {
    fn from(error: StorageError) -> Self {
        Self::Read(error)
    }
}

impl std::fmt::Display for UnwindowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(error) => error.fmt(f),
            Self::MissingWindow => f.write_str("XOR record reuses an undefined window"),
            Self::InvalidWindow { leading, width } => {
                write!(
                    f,
                    "XOR window has {leading} leading zeros and width {width}"
                )
            }
        }
    }
}

impl std::error::Error for UnwindowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(error) => Some(error),
            _ => None,
        }
    }
}
