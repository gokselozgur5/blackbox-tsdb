use crate::TagDictionary;

const MAGIC: &[u8; 4] = b"BTD1";
pub(crate) const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const LENGTH_BYTES: usize = 4;
const MAX_STRINGS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatError {
    ImageTooLarge,
    InvalidHeader,
    Truncated,
    InvalidUtf8,
    DuplicateString,
    TrailingBytes,
}

impl TagDictionary {
    /// Encodes a versioned image in identifier order.
    ///
    /// The image starts with `BTD1` and a string count. Each string starts with
    /// its byte length and then its exact UTF-8 bytes. Counts and lengths are
    /// little-endian 32-bit integers. Images are limited to 64 MiB and one
    /// million strings.
    pub fn encode(&self) -> Result<Vec<u8>, FormatError> {
        if self.strings.len() > MAX_STRINGS {
            return Err(FormatError::ImageTooLarge);
        }
        let mut image = Vec::from(MAGIC.as_slice());
        image.extend_from_slice(&(self.strings.len() as u32).to_le_bytes());
        for text in &self.strings {
            let remaining = MAX_IMAGE_BYTES - image.len();
            if remaining < LENGTH_BYTES || text.len() > remaining - LENGTH_BYTES {
                return Err(FormatError::ImageTooLarge);
            }
            image.extend_from_slice(&(text.len() as u32).to_le_bytes());
            image.extend_from_slice(text.as_bytes());
        }
        Ok(image)
    }

    /// Restores a dictionary from a complete image in the format used by `encode`.
    pub fn decode(image: &[u8]) -> Result<Self, FormatError> {
        if image.len() > MAX_IMAGE_BYTES {
            return Err(FormatError::ImageTooLarge);
        }
        let header = image.get(..MAGIC.len()).ok_or(FormatError::Truncated)?;
        if header != MAGIC {
            return Err(FormatError::InvalidHeader);
        }
        let mut rest = &image[MAGIC.len()..];
        let count = read_length(&mut rest)?;
        if count > MAX_STRINGS {
            return Err(FormatError::ImageTooLarge);
        }
        let mut dictionary = Self::default();
        for index in 0..count {
            let length = read_length(&mut rest)?;
            let (bytes, tail) = rest
                .split_at_checked(length)
                .ok_or(FormatError::Truncated)?;
            rest = tail;
            let text = std::str::from_utf8(bytes).map_err(|_| FormatError::InvalidUtf8)?;
            let id = dictionary
                .intern(text)
                .map_err(|_| FormatError::ImageTooLarge)?;
            if id.0 as usize != index {
                return Err(FormatError::DuplicateString);
            }
        }
        if !rest.is_empty() {
            return Err(FormatError::TrailingBytes);
        }
        Ok(dictionary)
    }
}

fn read_length(rest: &mut &[u8]) -> Result<usize, FormatError> {
    let (bytes, tail) = rest
        .split_first_chunk::<LENGTH_BYTES>()
        .ok_or(FormatError::Truncated)?;
    *rest = tail;
    Ok(u32::from_le_bytes(*bytes) as usize)
}

impl std::fmt::Display for FormatError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::ImageTooLarge => "dictionary image exceeds its size limits",
            Self::InvalidHeader => "invalid dictionary header",
            Self::Truncated => "truncated dictionary image",
            Self::InvalidUtf8 => "dictionary string contains invalid UTF-8",
            Self::DuplicateString => "dictionary image contains a duplicate string",
            Self::TrailingBytes => "dictionary image contains trailing bytes",
        })
    }
}

impl std::error::Error for FormatError {}
