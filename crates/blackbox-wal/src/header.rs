use crate::StorageError;

const MAGIC: [u8; 4] = *b"BWAL";
const VERSION: u16 = 1;
pub const WAL_HEADER_LEN: usize = 16;

/// The metadata in a version 1 WAL file header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalHeader {
    pub flags: u16,
    pub created_ns: i64,
}

impl WalHeader {
    /// Encodes the header as its on-disk byte sequence.
    pub fn encode(self) -> [u8; WAL_HEADER_LEN] {
        let mut bytes = [0; WAL_HEADER_LEN];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4..6].copy_from_slice(&VERSION.to_le_bytes());
        bytes[6..8].copy_from_slice(&self.flags.to_le_bytes());
        bytes[8..].copy_from_slice(&self.created_ns.to_le_bytes());
        bytes
    }

    /// Decodes the header prefix, leaving any subsequent frame bytes unread.
    ///
    /// For a short buffer, the bounds error reports the requested header range.
    pub fn decode(bytes: &[u8]) -> Result<Self, StorageError> {
        let Some(header) = bytes.first_chunk::<WAL_HEADER_LEN>() else {
            return Err(StorageError::BoundsViolation {
                offset: 0,
                len: WAL_HEADER_LEN,
            });
        };
        let &[m0, m1, m2, m3, v0, v1, f0, f1, t0, t1, t2, t3, t4, t5, t6, t7] = header;
        if [m0, m1, m2, m3] != MAGIC {
            return Err(StorageError::InvalidMagic);
        }
        let version = u16::from_le_bytes([v0, v1]);
        if version != VERSION {
            return Err(StorageError::UnsupportedVersion(version));
        }
        Ok(Self {
            flags: u16::from_le_bytes([f0, f1]),
            created_ns: i64::from_le_bytes([t0, t1, t2, t3, t4, t5, t6, t7]),
        })
    }
}
