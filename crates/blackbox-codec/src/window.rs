use crate::{BitWriter, VecBitWriter, WriteError};

/// An in-memory Gorilla encoder for raw IEEE-754 binary64 bits.
///
/// Fields are written most significant bit first. The first value occupies
/// 64 bits without a tag. Later records encode the XOR with the previous value.
///
/// | Tag | Remaining fields |
/// | --- | --- |
/// | `0` | None. The raw bits repeat. |
/// | `10` | XOR payload across the entire previous window. |
/// | `11` | Five-bit leading zero count, six-bit payload width, then XOR payload. |
///
/// A window is the bit range between its leading and trailing zeros. A fresh
/// window clamps its leading zero count to 31 and uses the exact trailing zero
/// count. Its payload width is 64 minus those two counts and is encoded as zero
/// when it equals 64. A nonzero XOR reuses the previous window when all of its
/// set bits fit. Reuse and repetition leave the previous window intact.
#[derive(Debug, Default)]
pub struct XorEncoder {
    writer: VecBitWriter,
    previous: Option<u64>,
    window: Option<(u8, u8)>,
}

impl XorEncoder {
    /// Append the raw bits of a value, preserving the stream and state on error.
    ///
    /// # Errors
    ///
    /// Returns a write error if the record cannot fit or allocation fails.
    pub fn push(&mut self, bits: u64) -> Result<(), WriteError> {
        let mut window = self.window;
        let fields = self.next_fields(bits, &mut window);
        self.writer.try_write_fields(&fields, usize::MAX)?;
        self.previous = Some(bits);
        self.window = window;
        Ok(())
    }

    /// Predict the bit length of the next raw value without advancing the encoder.
    pub fn next_bit_len(&self, bits: u64) -> usize {
        let mut window = self.window;
        self.next_fields(bits, &mut window)
            .into_iter()
            .map(|(_, width)| usize::from(width))
            .sum()
    }

    fn next_fields(&self, bits: u64, window: &mut Option<(u8, u8)>) -> [(u64, u8); 2] {
        match self.previous.map(|previous| previous ^ bits) {
            None => [(bits, 64), (0, 0)],
            Some(0) => [(0, 1), (0, 0)],
            Some(xor) => {
                let leading = xor.leading_zeros() as u8;
                let trailing = xor.trailing_zeros() as u8;
                match *window {
                    Some((left, right)) if leading >= left && trailing >= right => {
                        [(0b10, 2), (xor >> right, 64 - left - right)]
                    }
                    _ => {
                        let left = leading.min(31);
                        let width = 64 - left - trailing;
                        *window = Some((left, trailing));
                        let header = (0b11 << 11) | (u64::from(left) << 6) | u64::from(width % 64);
                        [(header, 13), (xor >> trailing, width)]
                    }
                }
            }
        }
    }

    /// Return the number of encoded bits, excluding padding.
    pub fn bit_len(&self) -> usize {
        self.writer.bit_len()
    }

    /// Consume the encoder and return the bytes, with zero padding.
    pub fn finish(self) -> Vec<u8> {
        self.writer.finish()
    }
}
