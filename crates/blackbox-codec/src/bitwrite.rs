use crate::BitWriter;

/// An error returned when a bit field cannot be appended.
#[derive(Debug, PartialEq, Eq)]
pub enum WriteError {
    /// The field width exceeds 64 bits.
    InvalidWidth,
    /// The byte limit was exceeded, the bit cursor overflowed, or allocation failed.
    InsufficientCapacity,
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidWidth => "bit field width exceeds 64",
            Self::InsufficientCapacity => "insufficient capacity for bit field",
        })
    }
}

impl std::error::Error for WriteError {}

/// An in-memory bit writer. The first bit occupies the high bit of the first byte.
#[derive(Debug, Default)]
pub struct VecBitWriter {
    bytes: Vec<u8>,
    cursor: usize,
}

impl VecBitWriter {
    /// Return the number of bits written, excluding byte padding.
    pub fn bit_len(&self) -> usize {
        self.cursor
    }

    /// Append the low `bit_len` bits, most significant bit first.
    ///
    /// # Errors
    /// Returns an error without changing the stream if the field is invalid or
    /// cannot fit. The byte limit includes any partial last byte.
    pub fn try_write_bits(
        &mut self,
        value: u64,
        bit_len: u8,
        max_bytes: usize,
    ) -> Result<(), WriteError> {
        self.try_write_fields(&[(value, bit_len)], max_bytes)
    }

    pub(crate) fn try_write_fields(
        &mut self,
        fields: &[(u64, u8)],
        max_bytes: usize,
    ) -> Result<(), WriteError> {
        let mut end = self.cursor;
        for &(_, width) in fields {
            end = field_end(end, width)?;
        }
        let byte_len = end.div_ceil(8);
        if byte_len > max_bytes {
            return Err(WriteError::InsufficientCapacity);
        }
        self.bytes
            .try_reserve(byte_len - self.bytes.len())
            .map_err(|_| WriteError::InsufficientCapacity)?;
        self.bytes.resize(byte_len, 0);
        for &(value, width) in fields {
            self.cursor = pack(&mut self.bytes, self.cursor, value, width)
                .expect("validated fields must fit the resized buffer");
        }
        Ok(())
    }
}

impl BitWriter for VecBitWriter {
    fn write_bits(&mut self, value: u64, bit_len: u8) {
        self.try_write_bits(value, bit_len, usize::MAX)
            .expect("could not write bit field");
    }
    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

fn field_end(cursor: usize, bit_len: u8) -> Result<usize, WriteError> {
    if bit_len > 64 {
        return Err(WriteError::InvalidWidth);
    }
    let end = cursor.checked_add(usize::from(bit_len));
    end.ok_or(WriteError::InsufficientCapacity)
}

fn pack(bytes: &mut [u8], cursor: usize, value: u64, width: u8) -> Result<usize, WriteError> {
    let end = field_end(cursor, width)?;
    if end.div_ceil(8) > bytes.len() {
        return Err(WriteError::InsufficientCapacity);
    }
    for (position, shift) in (cursor..end).zip((0..width).rev()) {
        let mask = 0x80 >> (position % 8);
        let bit = (value >> shift) as u8 & 1;
        bytes[position / 8] = (bytes[position / 8] & !mask) | (bit * mask);
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::{pack, VecBitWriter, WriteError};
    use crate::BitWriter;

    #[test]
    fn rejects_a_record_that_fits_only_its_tag() {
        let mut writer = VecBitWriter::default();
        writer.write_bits(0b101, 3);
        assert_eq!(
            writer.try_write_fields(&[(0b1111, 4), (u64::MAX, 64)], 8),
            Err(WriteError::InsufficientCapacity)
        );
        writer.write_bits(0b10011, 5);
        assert_eq!(writer.finish(), [0xb3]);
    }

    #[test]
    fn rejects_cross_byte_overflow_before_changing_any_byte() {
        let mut bytes = [0xff, 0xff];
        let cursor = 7;
        assert_eq!(
            pack(&mut bytes, cursor, 0, 10),
            Err(WriteError::InsufficientCapacity)
        );
        assert_eq!(bytes, [0xff, 0xff]);

        assert_eq!(pack(&mut bytes, cursor, 1, 9), Ok(16));
        assert_eq!(bytes, [0xfe, 0x01]);
    }

    #[test]
    fn rejects_invalid_width_and_accepts_empty_field_at_capacity() {
        let mut bytes = [0xa5];
        assert_eq!(pack(&mut bytes, 0, 0, 65), Err(WriteError::InvalidWidth));
        assert_eq!(pack(&mut bytes, 8, u64::MAX, 0), Ok(8));
        assert_eq!(bytes, [0xa5]);
    }
}
