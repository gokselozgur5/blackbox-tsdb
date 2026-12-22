use crate::{BitWriter, VecBitWriter, WriteError};

type TimestampFields = [(u64, u8); 2];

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

/// An owning encoder for monotonic nanosecond timestamps.
///
/// Fields are written most significant bit first. The first timestamp is an
/// untagged 64-bit two's-complement value. The previous delta starts at zero,
/// so the second timestamp encodes its delta from the first against zero.
/// Equal timestamps are allowed and produce a current delta of zero.
///
/// Each later record uses the shortest applicable tag and payload.
///
/// | Change in delta | Tag | Payload |
/// | --- | --- | --- |
/// | Zero | `0` | None |
/// | -63 through 64 | `10` | 7 bits, change plus 63 |
/// | -255 through 256 | `110` | 9 bits, change plus 255 |
/// | -2047 through 2048 | `1110` | 12 bits, change plus 2047 |
/// | Other signed 64-bit changes | `1111` | 64-bit two's complement |
#[derive(Debug, Default)]
pub struct DeltaEncoder {
    writer: VecBitWriter,
    previous: Option<(i64, i64)>,
}

impl DeltaEncoder {
    /// Append a timestamp, preserving the stream and state on error.
    ///
    /// # Errors
    ///
    /// Returns an error if timestamps decrease, the delta arithmetic exceeds
    /// the signed 64-bit range, or the writer cannot reserve space.
    pub fn push(&mut self, timestamp: i64) -> Result<(), DeltaError> {
        let (fields, delta) = self.next_record(timestamp)?;
        self.writer
            .try_write_fields(&fields, usize::MAX)
            .map_err(DeltaError::Write)?;
        self.previous = Some((timestamp, delta));
        Ok(())
    }

    /// Predict the bit length of the next timestamp without advancing the encoder.
    ///
    /// # Errors
    /// Returns an error if the timestamp decreases or the delta exceeds the signed 64-bit range.
    pub fn next_bit_len(&self, timestamp: i64) -> Result<usize, DeltaError> {
        let (fields, _) = self.next_record(timestamp)?;
        Ok(fields
            .into_iter()
            .map(|(_, width)| usize::from(width))
            .sum())
    }

    fn next_record(&self, timestamp: i64) -> Result<(TimestampFields, i64), DeltaError> {
        if let Some((previous, previous_delta)) = self.previous {
            if timestamp < previous {
                return Err(DeltaError::OutOfOrderTimestamp);
            }
            let difference = i128::from(timestamp) - i128::from(previous);
            let delta = i64::try_from(difference).map_err(|_| DeltaError::ArithmeticOverflow)?;
            let change = i64::try_from(difference - i128::from(previous_delta))
                .map_err(|_| DeltaError::ArithmeticOverflow)?;
            let (tag, tag_width, payload, width) = match change {
                0 => (0, 1, 0, 0),
                -63..=64 => (0b10, 2, (change + 63) as u64, 7),
                -255..=256 => (0b110, 3, (change + 255) as u64, 9),
                -2047..=2048 => (0b1110, 4, (change + 2047) as u64, 12),
                _ => (0b1111, 4, change as u64, 64),
            };
            Ok(([(tag, tag_width), (payload, width)], delta))
        } else {
            Ok(([(timestamp as u64, 64), (0, 0)], 0))
        }
    }

    /// Return the number of encoded bits, excluding byte padding.
    pub fn bit_len(&self) -> usize {
        self.writer.bit_len()
    }

    /// Consume the encoder, padding any partial last byte with zero bits.
    /// An empty encoder produces an empty vector.
    ///
    /// Call [`Self::bit_len`] before consuming the encoder to obtain the
    /// valid bit count for [`crate::SliceBitReader`].
    pub fn finish(self) -> Vec<u8> {
        self.writer.finish()
    }
}
