use crate::{BitReader, SliceBitReader, StorageError};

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

/// A decoder for raw binary64 bits written by [`crate::XorEncoder`].
#[derive(Debug)]
pub struct XorDecoder<'a> {
    reader: SliceBitReader<'a>,
    previous: Option<u64>,
    window: Option<(u8, u8)>, // Payload width and trailing zero count.
}

impl<'a> XorDecoder<'a> {
    /// Begin at bit zero, excluding byte padding from `valid_bits`.
    ///
    /// # Errors
    /// Returns a bounds error if the slice cannot hold the specified bits.
    pub fn new(bytes: &'a [u8], valid_bits: usize) -> Result<Self, StorageError> {
        Ok(Self {
            reader: SliceBitReader::new(bytes, valid_bits)?,
            previous: None,
            window: None,
        })
    }

    /// Decode the next raw value, returning `None` at the logical end.
    ///
    /// # Errors
    /// A truncated record, undefined reused window, or invalid window width
    /// returns an error and preserves the decoder state.
    pub fn next_bits(&mut self) -> Result<Option<u64>, UnwindowError> {
        if self.reader.remaining_bits() == 0 {
            return Ok(None);
        }

        let mut reader = self.reader.clone();
        let mut window = self.window;
        let bits = match self.previous {
            None => reader.read_bits(64)?,
            Some(previous) if !reader.read_bit()? => previous,
            Some(previous) => {
                let (width, trailing) = if reader.read_bit()? {
                    let leading = reader.read_bits(5)? as u8;
                    let encoded_width = reader.read_bits(6)? as u8;
                    let width = if encoded_width == 0 {
                        64
                    } else {
                        encoded_width
                    };
                    let trailing = 64u8
                        .checked_sub(leading + width)
                        .ok_or(UnwindowError::InvalidWindow { leading, width })?;
                    window = Some((width, trailing));
                    (width, trailing)
                } else {
                    window.ok_or(UnwindowError::MissingWindow)?
                };
                previous ^ (reader.read_bits(width)? << trailing)
            }
        };

        self.reader = reader;
        self.previous = Some(bits);
        self.window = window;
        Ok(Some(bits))
    }

    /// Advance over one value, returning `true` when a value was skipped.
    ///
    /// At the logical end, returns `false`. Later reads use the updated XOR state.
    ///
    /// # Errors
    /// Returns the same errors as [`Self::next_bits`] and preserves state on error.
    pub fn skip_value(&mut self) -> Result<bool, UnwindowError> {
        self.next_bits().map(|bits| bits.is_some())
    }
}
