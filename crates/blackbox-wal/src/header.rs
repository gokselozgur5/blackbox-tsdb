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
}
