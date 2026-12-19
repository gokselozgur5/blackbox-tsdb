use crate::TagDictionary;

const MAGIC: &[u8; 4] = b"BTD1";
pub(crate) const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const HEADER_BYTES: usize = 8;
const LENGTH_BYTES: usize = 4;
const MAX_STRINGS: usize = (MAX_IMAGE_BYTES - HEADER_BYTES) / LENGTH_BYTES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatError {
    ImageTooLarge,
}

impl TagDictionary {
    /// Encodes a versioned image in identifier order. Integers are little-endian.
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
}
