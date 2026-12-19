//! Independent compressed series blocks.

/// The identifier stored in a segment block header.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeriesId(pub u32);

/// One timestamp and its binary64 measurement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub t_ns: i64,
    pub value: f64,
}

/// An error returned while encoding or validating a series block.
#[derive(Debug, PartialEq, Eq)]
pub enum BlockError {
    EmptyBlock,
    SampleCountOverflow,
    PayloadLengthOverflow,
    InvalidLength,
    InvalidSampleCount,
    NonzeroPadding,
    ChecksumMismatch { stored: u32, computed: u32 },
    AllocationFailed,
    TimestampEncode(blackbox_codec::DeltaError),
    ValueEncode(blackbox_codec::WriteError),
    TimestampDecode(blackbox_codec::UndeltaError),
    ValueDecode(blackbox_codec::UnwindowError),
}

impl std::fmt::Display for BlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyBlock => f.write_str("series block is empty"),
            Self::SampleCountOverflow => f.write_str("sample count exceeds u32"),
            Self::PayloadLengthOverflow => f.write_str("payload bit length exceeds u32"),
            Self::InvalidLength => f.write_str("invalid block or stream length"),
            Self::InvalidSampleCount => f.write_str("stream does not match the sample count"),
            Self::NonzeroPadding => f.write_str("stream padding contains nonzero bits"),
            Self::ChecksumMismatch { stored, computed } => {
                write!(f, "CRC mismatch ({stored:08x} != {computed:08x})")
            }
            Self::AllocationFailed => f.write_str("could not allocate series block storage"),
            Self::TimestampEncode(error) => write!(f, "timestamp encoding failed: {error}"),
            Self::ValueEncode(error) => write!(f, "value encoding failed: {error}"),
            Self::TimestampDecode(error) => write!(f, "timestamp decoding failed: {error}"),
            Self::ValueDecode(error) => write!(f, "value decoding failed: {error}"),
        }
    }
}

impl std::error::Error for BlockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::TimestampEncode(error) => Some(error),
            Self::ValueEncode(error) => Some(error),
            Self::TimestampDecode(error) => Some(error),
            Self::ValueDecode(error) => Some(error),
            _ => None,
        }
    }
}

const HEADER_LEN: usize = 16;
const STREAM_PREFIX_LEN: usize = 4;
fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

/// The framing fields of a complete, checksum-verified block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockHeader {
    pub series_id: SeriesId,
    pub sample_count: u32,
    pub bit_len: u32,
}

impl BlockHeader {
    /// Validate the envelope of a single block, excluding stream contents.
    pub fn parse(block: &[u8]) -> Result<Self, BlockError> {
        let header = block.get(..HEADER_LEN).ok_or(BlockError::InvalidLength)?;
        let [stored, id, count, bit_len] = [0, 4, 8, 12].map(|offset| read_u32(header, offset));
        let count_after_first = u64::from(count.checked_sub(1).ok_or(BlockError::EmptyBlock)?);
        let fixed_bits = (STREAM_PREFIX_LEN as u64 + 16) * 8;
        if block.len() != HEADER_LEN + (bit_len as usize).div_ceil(8)
            || u64::from(bit_len) < fixed_bits + count_after_first * 2
            || u64::from(bit_len) > fixed_bits + count_after_first * 145 + 7
        {
            return Err(BlockError::InvalidLength);
        }
        let computed = crc32c(&block[4..]);
        if stored != computed {
            return Err(BlockError::ChecksumMismatch { stored, computed });
        }
        Ok(Self {
            series_id: SeriesId(id),
            sample_count: count,
            bit_len,
        })
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(*bytes[offset..].first_chunk().unwrap())
}
