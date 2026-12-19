use crate::format::MAX_IMAGE_BYTES;
use crate::{FormatError, TagDictionary};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

#[derive(Debug)]
pub enum PersistenceError {
    Io(io::Error),
    Format(FormatError),
}

impl TagDictionary {
    /// Loads an entire dictionary from a bounded file image.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, PersistenceError> {
        let mut image = Vec::new();
        File::open(path)
            .map_err(PersistenceError::Io)?
            .take(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_end(&mut image)
            .map_err(PersistenceError::Io)?;
        Self::decode(&image).map_err(PersistenceError::Format)
    }
}
