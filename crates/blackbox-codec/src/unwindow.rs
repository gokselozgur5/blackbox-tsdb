use crate::StorageError;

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
    reader: crate::SliceBitReader<'a>,
    previous: Option<u64>,
    window: Option<(u8, u8)>,
}

impl<'a> XorDecoder<'a> {
    /// Begin at bit zero, excluding byte padding from `valid_bits`.
    ///
    /// # Errors
    /// Returns a bounds error if the slice cannot hold the specified bits.
    pub fn new(bytes: &'a [u8], valid_bits: usize) -> Result<Self, StorageError> {
        Ok(Self {
            reader: crate::SliceBitReader::new(bytes, valid_bits)?,
            previous: None,
            window: None,
        })
    }
}
