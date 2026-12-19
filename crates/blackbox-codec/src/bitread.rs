/// An error returned when a codec operation exceeds its bounds.
#[derive(Debug, PartialEq, Eq)]
pub enum StorageError {
    /// A requested bit range exceeds the available data or supported field width.
    BoundsViolation {
        /// Zero-based starting bit offset in the input slice.
        offset: u64,
        /// Requested number of bits.
        len: usize,
    },
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BoundsViolation { offset, len } => {
                write!(f, "invalid bit range at offset {offset} with length {len}")
            }
        }
    }
}

impl std::error::Error for StorageError {}

/// An in-memory reader for a bitstream borrowed for `'a`.
///
/// Bits are read most significant bit first within each byte and field.
pub trait BitReader<'a> {
    /// Read the next bit, leaving the position unchanged on error.
    fn read_bit(&mut self) -> Result<bool, StorageError> {
        self.read_bits(1).map(|bit| bit != 0)
    }

    /// Read a field of zero through 64 bits into the low bits of the result.
    ///
    /// A zero-width read returns zero. An error leaves the position unchanged.
    fn read_bits(&mut self, bit_len: u8) -> Result<u64, StorageError>;
}
