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

/// A bit position captured from a [`SliceBitReader`].
#[derive(Clone, Copy, Debug)]
pub struct BitCheckpoint<'a> {
    bytes: &'a [u8],
    position: usize,
}

/// An error returned when a checkpoint cannot be restored.
#[derive(Debug, PartialEq, Eq)]
pub enum CheckpointError {
    /// The checkpoint was captured over a different backing slice.
    ForeignBlock,
    /// The captured position exceeds the reader's logical end.
    BeyondValidBits {
        /// Captured bit position.
        position: usize,
        /// Logical end of the reader being restored.
        valid_bits: usize,
    },
}

impl std::fmt::Display for CheckpointError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ForeignBlock => f.write_str("checkpoint belongs to a different block"),
            Self::BeyondValidBits {
                position,
                valid_bits,
            } => write!(
                f,
                "checkpoint position {position} exceeds {valid_bits} valid bits"
            ),
        }
    }
}

impl std::error::Error for CheckpointError {}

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

/// A reader over a borrowed slice with an explicit logical end.
#[derive(Clone, Debug)]
pub struct SliceBitReader<'a> {
    bytes: &'a [u8],
    valid_bits: usize,
    position: usize,
}

impl<'a> SliceBitReader<'a> {
    /// Start at bit zero and expose only the first `valid_bits` bits.
    ///
    /// # Errors
    /// Returns a bounds violation at offset zero if the slice is too short.
    pub fn new(bytes: &'a [u8], valid_bits: usize) -> Result<Self, StorageError> {
        if valid_bits.div_ceil(8) > bytes.len() {
            return Err(StorageError::BoundsViolation {
                offset: 0,
                len: valid_bits,
            });
        }
        Ok(Self {
            bytes,
            valid_bits,
            position: 0,
        })
    }

    /// Return the number of unread bits within the logical input limit.
    pub fn remaining_bits(&self) -> usize {
        self.valid_bits - self.position
    }

    /// Return the number of bits consumed, or the offset of the next bit.
    pub fn position(&self) -> usize {
        self.position
    }

    /// Capture the current position for a later [`restore`](Self::restore).
    pub fn checkpoint(&self) -> BitCheckpoint<'a> {
        BitCheckpoint {
            bytes: self.bytes,
            position: self.position,
        }
    }

    /// Move back or forward to a captured position.
    ///
    /// # Errors
    /// Returns an error, leaving the position unchanged, if the
    /// checkpoint was captured over a different backing slice or its position
    /// exceeds this reader's valid bits. Equal contents do not make two slices
    /// the same block.
    ///
    /// Empty slices are the exception: a checkpoint captured over any empty
    /// slice restores into any reader over an empty slice, at position zero.
    /// An empty and a non-empty slice never match.
    pub fn restore(&mut self, checkpoint: &BitCheckpoint<'_>) -> Result<(), CheckpointError> {
        let same_block = if checkpoint.bytes.is_empty() || self.bytes.is_empty() {
            checkpoint.bytes.is_empty() && self.bytes.is_empty()
        } else {
            std::ptr::eq(checkpoint.bytes, self.bytes)
        };
        if !same_block {
            return Err(CheckpointError::ForeignBlock);
        }
        if checkpoint.position > self.valid_bits {
            return Err(CheckpointError::BeyondValidBits {
                position: checkpoint.position,
                valid_bits: self.valid_bits,
            });
        }
        self.position = checkpoint.position;
        Ok(())
    }

    /// Return the next field without advancing the position.
    ///
    /// Bits are returned in the low bits, most significant bit first within
    /// the field. A zero-width peek returns zero, including at the logical end.
    ///
    /// # Errors
    /// Returns a bounds violation if `bit_len` exceeds 64 or the remaining bits.
    pub fn peek_bits(&self, bit_len: u8) -> Result<u64, StorageError> {
        let len = usize::from(bit_len);
        if len > 64 || len > self.remaining_bits() {
            return Err(StorageError::BoundsViolation {
                offset: self.position as u64,
                len,
            });
        }
        let end = self.position + len;
        let mut value = 0;
        for bit in self.position..end {
            value = (value << 1) | u64::from((self.bytes[bit / 8] >> (7 - bit % 8)) & 1);
        }
        Ok(value)
    }
}

impl<'a> BitReader<'a> for SliceBitReader<'a> {
    fn read_bits(&mut self, bit_len: u8) -> Result<u64, StorageError> {
        let value = self.peek_bits(bit_len)?;
        self.position += usize::from(bit_len);
        Ok(value)
    }
}
