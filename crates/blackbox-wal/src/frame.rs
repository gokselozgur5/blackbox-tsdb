use crate::{crc32c, SeriesId, StorageError};

const FRAME_HEADER_LEN: usize = 18;

/// A WAL record with an uninterpreted payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalFrame<'a> {
    pub series: SeriesId,
    pub t_ns: i64,
    pub payload: &'a [u8],
}

impl WalFrame<'_> {
    /// Encodes one record. Errors report the supplied absolute record offset.
    pub fn encode(self, offset: u64) -> Result<Vec<u8>, StorageError> {
        let len = u16::try_from(self.payload.len()).map_err(|_| StorageError::BoundsViolation {
            offset,
            len: self.payload.len(),
        })?;
        let mut bytes = Vec::with_capacity(FRAME_HEADER_LEN + usize::from(len));
        bytes.extend_from_slice(&[0; 4]);
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(&self.series.0.to_le_bytes());
        bytes.extend_from_slice(&self.t_ns.to_le_bytes());
        bytes.extend_from_slice(self.payload);
        let crc = crc32c(&bytes[4..]);
        bytes[..4].copy_from_slice(&crc.to_le_bytes());
        Ok(bytes)
    }
}
