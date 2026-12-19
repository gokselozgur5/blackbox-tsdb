use crate::WriteError;

/// An error returned when a timestamp cannot be encoded.
#[derive(Debug, PartialEq, Eq)]
pub enum DeltaError {
    /// The new timestamp precedes the previous timestamp.
    OutOfOrderTimestamp,
    /// The delta or delta-of-delta does not fit in a signed 64-bit integer.
    ArithmeticOverflow,
    /// The encoded record could not be appended.
    Write(WriteError),
}

impl std::fmt::Display for DeltaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutOfOrderTimestamp => f.write_str("timestamp precedes the previous timestamp"),
            Self::ArithmeticOverflow => f.write_str("timestamp delta arithmetic exceeds i64"),
            Self::Write(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for DeltaError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Write(error) => Some(error),
            _ => None,
        }
    }
}
