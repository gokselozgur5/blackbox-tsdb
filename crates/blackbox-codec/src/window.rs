use crate::{BitWriter, VecBitWriter, WriteError};

/// An in-memory Gorilla encoder for raw IEEE-754 binary64 bits.
#[derive(Debug, Default)]
pub struct XorEncoder {
    writer: VecBitWriter,
    previous: Option<u64>,
    window: Option<(u8, u8)>,
}
impl XorEncoder {
    /// Append a value, preserving the stream and encoder state on error.
    pub fn push(&mut self, bits: u64) -> Result<(), WriteError> {
        let mut window = self.window;
        let fields = match self.previous.map(|previous| previous ^ bits) {
            None => [(bits, 64), (0, 0)],
            Some(0) => [(0, 1), (0, 0)],
            Some(xor) => {
                let leading = xor.leading_zeros() as u8;
                let trailing = xor.trailing_zeros() as u8;
                match window {
                    Some((left, right)) if leading >= left && trailing >= right => {
                        [(0b10, 2), (xor >> right, 64 - left - right)]
                    }
                    _ => {
                        let left = leading.min(31);
                        let width = 64 - left - trailing;
                        window = Some((left, trailing));
                        let header = (0b11 << 11) | (u64::from(left) << 6) | u64::from(width % 64);
                        [(header, 13), (xor >> trailing, width)]
                    }
                }
            }
        };
        self.writer.try_write_fields(&fields, usize::MAX)?;
        self.previous = Some(bits);
        self.window = window;
        Ok(())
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
