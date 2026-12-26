//! Independent compressed series blocks.
//!
//! The 16-byte header consists of four little-endian u32 fields in order:
//! CRC-32C, series ID, nonzero sample count, and payload bit length. The
//! checksum covers every byte after the checksum field, including padding.
//!
//! The payload begins with a little-endian u32 timestamp bit length, followed
//! by the delta-of-delta stream and then the Gorilla XOR stream. Each stream
//! starts on a byte boundary. The header bit length includes the 32-bit
//! prefix, the timestamp stream rounded up to whole bytes, and the valid XOR
//! bits. Thus subtracting the prefix and the aligned timestamp length gives
//! the valid XOR bit length, and rounding the header bit length up to whole
//! bytes gives the on-disk payload size.
//!
//! Unused low bits in each stream's final byte must be zero. Each decoder
//! must consume exactly its valid bits while producing the declared count.
//! Timestamps are nondecreasing, and the first and last decoded timestamps
//! give the inclusive bounds for the segment index.

use blackbox_codec::{DeltaDecoder, DeltaEncoder, XorDecoder, XorEncoder};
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
pub(crate) fn crc32c(bytes: &[u8]) -> u32 {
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
    /// Validate framing, checksum, stream lengths, and padding.
    pub fn parse(block: &[u8]) -> Result<Self, BlockError> {
        let header = Self::parse_envelope(block)?;
        header.streams(block)?;
        Ok(header)
    }

    fn parse_envelope(block: &[u8]) -> Result<Self, BlockError> {
        let header = block.get(..HEADER_LEN).ok_or(BlockError::InvalidLength)?;
        let [stored, id, count, bit_len] = [0, 4, 8, 12].map(|offset| read_u32(header, offset));
        let count_after_first = u64::from(count.checked_sub(1).ok_or(BlockError::EmptyBlock)?);
        // The first pair uses 128 bits. Each later pair uses 2 through 145 bits.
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

fn sample_count(count: usize) -> Result<u32, BlockError> {
    let count = u32::try_from(count).map_err(|_| BlockError::SampleCountOverflow)?;
    if count == 0 {
        return Err(BlockError::EmptyBlock);
    }
    Ok(count)
}

fn payload_bits(timestamp_bits: usize, value_bits: usize) -> Result<u32, BlockError> {
    let aligned = (STREAM_PREFIX_LEN as u128 + timestamp_bits.div_ceil(8) as u128) * 8;
    u32::try_from(aligned + value_bits as u128).map_err(|_| BlockError::PayloadLengthOverflow)
}

/// Encode one nonempty, timestamp-ordered series block.
pub fn encode_block(series_id: SeriesId, samples: &[Sample]) -> Result<Vec<u8>, BlockError> {
    let count = sample_count(samples.len())?;
    let minimum =
        usize::try_from(u64::from(count) + 63).map_err(|_| BlockError::PayloadLengthOverflow)?;
    payload_bits(minimum, minimum)?;
    let mut timestamps = DeltaEncoder::default();
    let mut values = XorEncoder::default();
    for sample in samples {
        timestamps
            .push(sample.t_ns)
            .map_err(BlockError::TimestampEncode)?;
        values
            .push(sample.value.to_bits())
            .map_err(BlockError::ValueEncode)?;
        payload_bits(timestamps.bit_len(), values.bit_len())?;
    }
    let bit_len = payload_bits(timestamps.bit_len(), values.bit_len())?;
    let timestamp_bits = timestamps.bit_len() as u32;
    let mut block = Vec::new();
    block
        .try_reserve_exact(HEADER_LEN + (bit_len as usize).div_ceil(8))
        .map_err(|_| BlockError::AllocationFailed)?;
    for field in [0, series_id.0, count, bit_len, timestamp_bits] {
        block.extend_from_slice(&field.to_le_bytes());
    }
    block.extend_from_slice(&timestamps.finish());
    block.extend_from_slice(&values.finish());
    let checksum = crc32c(&block[4..]);
    block[..4].copy_from_slice(&checksum.to_le_bytes());
    Ok(block)
}

/// Samples from one block and the corresponding stored framing fields.
#[derive(Debug, PartialEq)]
pub struct DecodedBlock {
    pub header: BlockHeader,
    pub samples: Vec<Sample>,
}

impl DecodedBlock {
    /// Return the inclusive minimum and maximum timestamps for the segment index.
    pub fn bounds(&self) -> Option<(i64, i64)> {
        Some((self.samples.first()?.t_ns, self.samples.last()?.t_ns))
    }
}

impl BlockHeader {
    fn streams(self, block: &[u8]) -> Result<[(&[u8], usize); 2], BlockError> {
        let timestamp_bits = read_u32(block, HEADER_LEN) as usize;
        let value_offset = payload_bits(timestamp_bits, 0)?;
        let value_bits = self
            .bit_len
            .checked_sub(value_offset)
            .ok_or(BlockError::InvalidLength)? as usize;
        let minimum = u64::from(self.sample_count) + 63;
        if (timestamp_bits as u64) < minimum || (value_bits as u64) < minimum {
            return Err(BlockError::InvalidSampleCount);
        }
        let value_start = HEADER_LEN + value_offset as usize / 8;
        let streams = [
            (
                &block[HEADER_LEN + STREAM_PREFIX_LEN..value_start],
                timestamp_bits,
            ),
            (&block[value_start..], value_bits),
        ];
        for (bytes, valid_bits) in streams {
            let padding = (8 - valid_bits % 8) % 8;
            if bytes
                .last()
                .is_some_and(|byte| byte & ((1 << padding) - 1) != 0)
            {
                return Err(BlockError::NonzeroPadding);
            }
        }
        Ok(streams)
    }
}

/// Decode exactly one complete block, validating both streams before returning samples.
pub fn decode_block(block: &[u8]) -> Result<DecodedBlock, BlockError> {
    let mut samples = Vec::new();
    let header = visit_samples(block, |t_ns, bits| {
        samples
            .try_reserve(1)
            .map_err(|_| BlockError::AllocationFailed)?;
        samples.push(materialize_sample(t_ns, bits));
        Ok(())
    })?;
    Ok(DecodedBlock { header, samples })
}

/// Validate both sample streams and return the header and inclusive time bounds.
pub fn validate_block(block: &[u8]) -> Result<(BlockHeader, (i64, i64)), BlockError> {
    let mut first = None;
    let mut last = 0;
    let header = visit_samples(block, |t_ns, _| {
        first.get_or_insert(t_ns);
        last = t_ns;
        Ok(())
    })?;
    Ok((header, (first.ok_or(BlockError::EmptyBlock)?, last)))
}

pub(crate) fn sample_decoders(
    header: BlockHeader,
    block: &[u8],
) -> Result<(DeltaDecoder<'_>, XorDecoder<'_>), BlockError> {
    let [(timestamp_bytes, timestamp_bits), (value_bytes, value_bits)] = header.streams(block)?;
    let timestamps = make_timestamp_decoder((timestamp_bytes, timestamp_bits))?;
    let values = XorDecoder::new(value_bytes, value_bits)
        .map_err(|error| BlockError::ValueDecode(error.into()))?;
    Ok((timestamps, values))
}

pub(crate) fn timestamp_decoder(
    header: BlockHeader,
    block: &[u8],
) -> Result<DeltaDecoder<'_>, BlockError> {
    let [timestamp_stream, _] = header.streams(block)?;
    make_timestamp_decoder(timestamp_stream)
}

fn make_timestamp_decoder((bytes, bits): (&[u8], usize)) -> Result<DeltaDecoder<'_>, BlockError> {
    DeltaDecoder::new(bytes, bits).map_err(|error| BlockError::TimestampDecode(error.into()))
}

pub(crate) fn read_sample(
    timestamps: &mut DeltaDecoder<'_>,
    values: &mut XorDecoder<'_>,
) -> Result<Sample, BlockError> {
    let (t_ns, bits) = read_sample_bits(timestamps, values)?;
    Ok(materialize_sample(t_ns, bits))
}

#[cfg(test)]
std::thread_local! {
    pub(crate) static FLOAT_MATERIALIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn materialize_sample(t_ns: i64, bits: u64) -> Sample {
    #[cfg(test)]
    FLOAT_MATERIALIZATIONS.with(|count| count.set(count.get() + 1));
    Sample {
        t_ns,
        value: f64::from_bits(bits),
    }
}

pub(crate) fn read_timestamp(timestamps: &mut DeltaDecoder<'_>) -> Result<i64, BlockError> {
    timestamps
        .next_timestamp()
        .map_err(BlockError::TimestampDecode)?
        .ok_or(BlockError::InvalidSampleCount)
}

fn read_sample_bits(
    timestamps: &mut DeltaDecoder<'_>,
    values: &mut XorDecoder<'_>,
) -> Result<(i64, u64), BlockError> {
    let t_ns = read_timestamp(timestamps)?;
    let bits = values
        .next_bits()
        .map_err(BlockError::ValueDecode)?
        .ok_or(BlockError::InvalidSampleCount)?;
    Ok((t_ns, bits))
}

pub(crate) fn visit_samples(
    block: &[u8],
    mut visit: impl FnMut(i64, u64) -> Result<(), BlockError>,
) -> Result<BlockHeader, BlockError> {
    let header = BlockHeader::parse_envelope(block)?;
    let (mut timestamps, mut values) = sample_decoders(header, block)?;
    for _ in 0..header.sample_count {
        let (t_ns, bits) = read_sample_bits(&mut timestamps, &mut values)?;
        visit(t_ns, bits)?;
    }
    if timestamps
        .next_timestamp()
        .map_err(BlockError::TimestampDecode)?
        .is_some()
        || values
            .next_bits()
            .map_err(BlockError::ValueDecode)?
            .is_some()
    {
        return Err(BlockError::InvalidSampleCount);
    }
    Ok(header)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unrepresentable_field_lengths_without_allocating() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(
            sample_count(u32::MAX as usize + 1),
            Err(BlockError::SampleCountOverflow)
        );
        assert_eq!(payload_bits(64, u32::MAX as usize - 96), Ok(u32::MAX));
        assert_eq!(
            payload_bits(64, u32::MAX as usize - 95),
            Err(BlockError::PayloadLengthOverflow)
        );
    }

    #[test]
    fn uses_the_castagnoli_checksum() {
        assert_eq!(crc32c(b"123456789"), 0xe306_9283);
    }

    fn refresh_checksum(block: &mut [u8]) {
        let checksum = crc32c(&block[4..]);
        block[..4].copy_from_slice(&checksum.to_le_bytes());
    }

    fn repeated_samples(count: usize) -> Vec<u8> {
        encode_block(
            SeriesId(1),
            &vec![
                Sample {
                    t_ns: 0,
                    value: 0.0
                };
                count
            ],
        )
        .unwrap()
    }

    #[test]
    fn rejects_nonzero_padding_in_either_stream() {
        let original = repeated_samples(2);
        for offset in [28, 37] {
            let mut block = original.clone();
            block[offset] |= 1;
            refresh_checksum(&mut block);
            assert_eq!(decode_block(&block), Err(BlockError::NonzeroPadding));
        }
    }

    #[test]
    fn rejects_stream_records_beyond_the_declared_count() {
        let mut block = repeated_samples(3);
        block[8..12].copy_from_slice(&2u32.to_le_bytes());
        refresh_checksum(&mut block);
        assert_eq!(decode_block(&block), Err(BlockError::InvalidSampleCount));
    }

    #[test]
    fn rejects_a_decreasing_timestamp_with_a_valid_checksum() {
        let samples = [
            Sample {
                t_ns: 10,
                value: 0.0,
            },
            Sample {
                t_ns: 11,
                value: 0.0,
            },
        ];
        let mut block = encode_block(SeriesId(1), &samples).unwrap();
        block[28] = 0x9f; // Tag 10 followed by biased delta 62, representing -1.
        refresh_checksum(&mut block);
        assert_eq!(
            decode_block(&block),
            Err(BlockError::TimestampDecode(
                blackbox_codec::UndeltaError::OutOfOrderTimestamp,
            ))
        );
    }

    #[test]
    fn rejects_streams_that_end_before_the_declared_count() {
        let samples = [
            Sample {
                t_ns: 10,
                value: 0.0,
            },
            Sample {
                t_ns: 11,
                value: f64::from_bits(u64::MAX),
            },
        ];
        let mut block = encode_block(SeriesId(1), &samples).unwrap();
        block[8..12].copy_from_slice(&3u32.to_le_bytes());
        refresh_checksum(&mut block);
        assert_eq!(decode_block(&block), Err(BlockError::InvalidSampleCount));
    }
}
