use crate::{crc32c, Sample, SeriesId, StorageError};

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

impl<'a> WalFrame<'a> {
    /// Checks one record and returns its borrowed payload and consumed byte count.
    /// Errors report the supplied absolute record offset.
    pub fn decode(bytes: &'a [u8], offset: u64) -> Result<(Self, usize), StorageError> {
        let header =
            bytes
                .first_chunk::<FRAME_HEADER_LEN>()
                .ok_or(StorageError::BoundsViolation {
                    offset,
                    len: FRAME_HEADER_LEN,
                })?;
        let &[c0, c1, c2, c3, l0, l1, s0, s1, s2, s3, t0, t1, t2, t3, t4, t5, t6, t7] = header;
        let consumed = FRAME_HEADER_LEN + usize::from(u16::from_le_bytes([l0, l1]));
        let record = bytes.get(..consumed).ok_or(StorageError::BoundsViolation {
            offset,
            len: consumed,
        })?;
        let expected_crc = u32::from_le_bytes([c0, c1, c2, c3]);
        let actual_crc = crc32c(&record[4..]);
        if expected_crc != actual_crc {
            return Err(StorageError::CorruptFrame {
                offset,
                expected_crc,
                actual_crc,
            });
        }
        Ok((
            Self {
                series: SeriesId(u32::from_le_bytes([s0, s1, s2, s3])),
                t_ns: i64::from_le_bytes([t0, t1, t2, t3, t4, t5, t6, t7]),
                payload: &record[FRAME_HEADER_LEN..],
            },
            consumed,
        ))
    }
}

/// Encodes a sample with its eight-byte IEEE-754 payload.
pub fn encode_sample(
    series: SeriesId,
    sample: Sample,
    offset: u64,
) -> Result<Vec<u8>, StorageError> {
    WalFrame {
        series,
        t_ns: sample.t_ns,
        payload: &sample.value.to_bits().to_le_bytes(),
    }
    .encode(offset)
}

/// Decodes one sample record and returns its series, sample, and consumed byte count.
pub fn decode_sample(bytes: &[u8], offset: u64) -> Result<(SeriesId, Sample, usize), StorageError> {
    let (frame, consumed) = WalFrame::decode(bytes, offset)?;
    let payload =
        <[u8; 8]>::try_from(frame.payload).map_err(|_| StorageError::BoundsViolation {
            offset,
            len: frame.payload.len(),
        })?;
    let sample = Sample {
        t_ns: frame.t_ns,
        value: f64::from_bits(u64::from_le_bytes(payload)),
    };
    Ok((frame.series, sample, consumed))
}
