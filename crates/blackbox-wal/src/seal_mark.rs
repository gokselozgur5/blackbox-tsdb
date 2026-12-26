use crate::{crc32c, Sample, SeriesId, StorageError, WalFrame};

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

    fn from_payload(payload: &[u8]) -> Option<Self> {
        let (head, name) = payload.split_first_chunk::<20>()?;
        let &[m0, m1, m2, m3, kind, 0, 0, 0, l0, l1, l2, l3, l4, l5, l6, l7, c0, c1, c2, c3] = head
        else {
            return None;
        };
        let image_len = u64::from_le_bytes([l0, l1, l2, l3, l4, l5, l6, l7]);
        let image_crc = u32::from_le_bytes([c0, c1, c2, c3]);
        if [m0, m1, m2, m3] != MAGIC {
            return None;
        }
        let kind = match kind {
            1 => return Self::begin(image_len, image_crc, name),
            2 if name.is_empty() => MarkKind::Committed,
            3 if name.is_empty() => MarkKind::Aborted,
            _ => return None,
        };
        Some(Self {
            kind,
            image_len,
            image_crc,
            name: String::new(),
        })
    }

    /// Returns the mark recording that this publication became durable.
    pub fn committed(&self) -> Self {
        self.resolved(MarkKind::Committed)
    }

    /// Returns the mark recording that this publication never happened.
    pub fn aborted(&self) -> Self {
        self.resolved(MarkKind::Aborted)
    }

    fn resolved(&self, kind: MarkKind) -> Self {
        Self {
            kind,
            name: String::new(),
            ..*self
        }
    }

    pub fn kind(&self) -> MarkKind {
        self.kind
    }

    /// Returns the recorded image length in bytes.
    pub fn image_len(&self) -> u64 {
        self.image_len
    }

    /// Returns the recorded CRC32C checksum of the image.
    pub fn image_crc(&self) -> u32 {
        self.image_crc
    }

    /// Returns true when `image` has the recorded length and checksum.
    pub fn names_image(&self, image: &[u8]) -> bool {
        self.image_len == image.len() as u64 && self.image_crc == crc32c(image)
    }

    /// Returns the destination file name, empty unless this is a `Begin` mark.
    pub fn name(&self) -> &str {
        &self.name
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

/// One record of a sample WAL.
#[derive(Clone, Debug, PartialEq)]
pub enum WalRecord {
    Sample(SeriesId, Sample),
    Mark(SealMark),
}

/// Decodes a sample or a seal mark and returns it with the consumed byte count.
pub fn decode_record(bytes: &[u8], offset: u64) -> Result<(WalRecord, usize), StorageError> {
    let (frame, consumed) = WalFrame::decode(bytes, offset)?;
    // Build the sample from this frame so that its checksum is computed once.
    if let Ok(payload) = <[u8; 8]>::try_from(frame.payload) {
        let sample = Sample {
            t_ns: frame.t_ns,
            value: f64::from_bits(u64::from_le_bytes(payload)),
        };
        return Ok((WalRecord::Sample(frame.series, sample), consumed));
    }
    let mark = SealMark::from_payload(frame.payload)
        .filter(|_| frame.series.0 == 0 && frame.t_ns == 0)
        .ok_or(StorageError::BoundsViolation {
            offset,
            len: frame.payload.len(),
        })?;
    Ok((WalRecord::Mark(mark), consumed))
}
