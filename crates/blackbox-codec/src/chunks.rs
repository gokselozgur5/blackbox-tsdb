use crate::{DeltaDecoder, UndeltaError, UnwindowError, XorDecoder};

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

fn decode_timestamps(bytes: &[u8], valid_bits: usize) -> Result<Vec<i64>, ChunkError> {
    let mut decoder = DeltaDecoder::new(bytes, valid_bits)
        .map_err(|error| ChunkError::Timestamp(error.into()))?;
    let mut timestamps = Vec::new();
    while let Some(timestamp) = decoder.next_timestamp()? {
        timestamps.push(timestamp);
    }
    Ok(timestamps)
}

fn decode_values(bytes: &[u8], valid_bits: usize) -> Result<Vec<u64>, ChunkError> {
    let mut decoder =
        XorDecoder::new(bytes, valid_bits).map_err(|error| ChunkError::Value(error.into()))?;
    let mut values = Vec::new();
    while let Some(bits) = decoder.next_bits()? {
        values.push(bits);
    }
    Ok(values)
}

/// Decode synchronized columns into reusable output slices.
/// Unequal byte lengths are allowed. Errors leave both outputs unchanged.
pub fn decode_chunks(
    timestamp_bytes: &[u8],
    timestamp_bits: usize,
    value_bytes: &[u8],
    value_bits: usize,
    timestamps: &mut Vec<i64>,
    values: &mut Vec<u64>,
) -> Result<(), ChunkError> {
    let decoded_timestamps = decode_timestamps(timestamp_bytes, timestamp_bits)?;
    let decoded_values = decode_values(value_bytes, value_bits)?;
    if decoded_timestamps.len() != decoded_values.len() {
        return Err(ChunkError::CountMismatch {
            timestamps: decoded_timestamps.len(),
            values: decoded_values.len(),
        });
    }
    timestamps.clear();
    timestamps.extend(decoded_timestamps);
    values.clear();
    values.extend(decoded_values);
    Ok(())
}
