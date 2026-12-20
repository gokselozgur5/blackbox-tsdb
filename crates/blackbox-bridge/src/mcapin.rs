//! MCAP import into catalog registrations and engine writes.

/// An MCAP import could not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McapInError {
    Io,
    Magic,
    Truncated,
    Malformed,
    MissingSchema { schema_id: u16 },
    TruncatedChunk,
    UnsupportedCompression,
    InvalidPayload,
    TimestampOverflow { log_time: u64 },
    DuplicateMetadata,
    Catalog,
    Write,
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], McapInError> {
        let end = self.pos.checked_add(n).ok_or(McapInError::Truncated)?;
        let slice = self.bytes.get(self.pos..end).ok_or(McapInError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    fn u16(&mut self) -> Result<u16, McapInError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, McapInError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, McapInError> {
        let mut raw = [0u8; 8];
        raw.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(raw))
    }
}
