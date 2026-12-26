use crate::{SeriesId, StorageError, WalFrame};

const MAGIC: [u8; 4] = *b"SEAL";
// Keeps a mark frame within 256 bytes, where tail repair checks every offset.
const MAX_NAME_LEN: usize = 218;

/// What a seal mark records about a segment publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    Begin = 1,
    Committed = 2,
    Aborted = 3,
}

/// A WAL record linking a segment image to a position in the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealMark {
    kind: MarkKind,
    image_len: u64,
    image_crc: u32,
    name: String,
}

impl SealMark {
    /// Announces a publication to the file `name`: 1 to 218 bytes of UTF-8.
    pub fn begin(image_len: u64, image_crc: u32, name: &[u8]) -> Option<Self> {
        let name = std::str::from_utf8(name).ok()?;
        (1..=MAX_NAME_LEN).contains(&name.len()).then(|| Self {
            kind: MarkKind::Begin,
            image_len,
            image_crc,
            name: name.to_owned(),
        })
    }

    /// Encodes the mark as one WAL frame at the given absolute offset.
    pub fn encode(&self, offset: u64) -> Result<Vec<u8>, StorageError> {
        let mut payload = MAGIC.to_vec();
        payload.extend([self.kind as u8, 0, 0, 0]);
        payload.extend(self.image_len.to_le_bytes());
        payload.extend(self.image_crc.to_le_bytes());
        payload.extend(self.name.as_bytes());
        let (series, t_ns, payload) = (SeriesId(0), 0, payload.as_slice());
        WalFrame {
            series,
            t_ns,
            payload,
        }
        .encode(offset)
    }
}
