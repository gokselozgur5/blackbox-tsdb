use crate::{BitReader, SliceBitReader, StorageError};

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

/// A decoder for monotonic timestamps written by [`crate::DeltaEncoder`].
#[derive(Debug)]
pub struct DeltaDecoder<'a> {
    reader: SliceBitReader<'a>,
    previous: Option<(i64, i64)>,
}

impl<'a> DeltaDecoder<'a> {
    /// Begin decoding with the specified bit count, excluding byte padding.
    ///
    /// # Errors
    /// Returns a bounds error if the slice cannot hold the specified bit count.
    pub fn new(bytes: &'a [u8], valid_bits: usize) -> Result<Self, StorageError> {
        Ok(Self {
            reader: SliceBitReader::new(bytes, valid_bits)?,
            previous: None,
        })
    }

    /// Advance by up to `count` timestamps, returning how many were skipped.
    /// Stops early at the logical end of the input.
    ///
    /// # Errors
    /// Returns the same errors as [`Self::next_timestamp`]. Successfully
    /// skipped records stay consumed, and the failing record stays unconsumed.
    pub fn skip_timestamps(&mut self, count: usize) -> Result<usize, UndeltaError> {
        for skipped in 0..count {
            if self.next_timestamp()?.is_none() {
                return Ok(skipped);
            }
        }
        Ok(count)
    }

    /// Decode the next timestamp, returning `None` at the logical end.
    ///
    /// # Errors
    /// Returns an error for a truncated record, arithmetic overflow, or a
    /// decreasing timestamp. An error preserves the cursor and state.
    pub fn next_timestamp(&mut self) -> Result<Option<i64>, UndeltaError> {
        if self.reader.remaining_bits() == 0 {
            return Ok(None);
        }
        let mut staged = self.reader.clone();
        let (timestamp, delta) = if let Some((previous, previous_delta)) = self.previous {
            let change = read_change(&mut staged)?;
            let delta = i64::try_from(i128::from(previous_delta) + i128::from(change))
                .map_err(|_| UndeltaError::ArithmeticOverflow)?;
            let timestamp = i64::try_from(i128::from(previous) + i128::from(delta))
                .map_err(|_| UndeltaError::ArithmeticOverflow)?;
            if timestamp < previous {
                return Err(UndeltaError::OutOfOrderTimestamp);
            }
            (timestamp, delta)
        } else {
            (staged.read_bits(64)? as i64, 0)
        };
        self.reader = staged;
        self.previous = Some((timestamp, delta));
        Ok(Some(timestamp))
    }
}

fn read_change(reader: &mut SliceBitReader<'_>) -> Result<i64, StorageError> {
    for (width, bias) in [(0, 0), (7, 63), (9, 255), (12, 2047)] {
        if !reader.read_bit()? {
            return Ok(reader.read_bits(width)? as i64 - bias);
        }
    }
    Ok(reader.read_bits(64)? as i64)
}
