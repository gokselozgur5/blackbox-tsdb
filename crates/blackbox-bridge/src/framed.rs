//! Bounded length-prefixed telemetry batch decoder.

use blackbox_wal::{Sample, SeriesId};

/// Bytes in the little-endian length prefix.
pub const FRAME_PREFIX_LEN: usize = 4;
/// Bytes in one sample: series, timestamp, and IEEE-754 bits.
pub const SAMPLE_PAYLOAD_LEN: u32 = 20;
/// Maximum accepted payload length.
pub const MAX_FRAME_LEN: u32 = 16 * 1024 * 1024;

/// One decoded sample from a framed telemetry batch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FramedSample {
    pub series: SeriesId,
    pub sample: Sample,
}

/// A framed batch could not be decoded or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    Io,
    Oversized { len: u32 },
    Truncated,
    Malformed { len: u32 },
    Write,
}

/// Incremental decoder for length-prefixed telemetry batches.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
}

impl FrameDecoder {
    /// Creates an empty decoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append `chunk` and return samples from newly completed batches.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<FramedSample>, FrameError> {
        self.buf.extend_from_slice(chunk);
        self.take_ready()
    }

    /// Surface a truncated final message when leftover bytes remain.
    pub fn finish(&self) -> Result<(), FrameError> {
        if self.buf.is_empty() {
            Ok(())
        } else {
            Err(FrameError::Truncated)
        }
    }

    fn take_ready(&mut self) -> Result<Vec<FramedSample>, FrameError> {
        let mut samples = Vec::new();
        loop {
            if self.buf.len() < FRAME_PREFIX_LEN {
                return Ok(samples);
            }
            let len = u32::from_le_bytes(
                self.buf[..FRAME_PREFIX_LEN]
                    .try_into()
                    .map_err(|_| FrameError::Malformed { len: 0 })?,
            );
            if len > MAX_FRAME_LEN {
                return Err(FrameError::Oversized { len });
            }
            let total = FRAME_PREFIX_LEN.saturating_add(len as usize);
            if self.buf.len() < total {
                return Ok(samples);
            }
            samples.extend(decode_batch(&self.buf[FRAME_PREFIX_LEN..total])?);
            self.buf.drain(..total);
        }
    }
}

fn decode_sample(payload: &[u8]) -> Option<FramedSample> {
    let payload: &[u8; SAMPLE_PAYLOAD_LEN as usize] = payload.try_into().ok()?;
    Some(FramedSample {
        series: SeriesId(u32::from_le_bytes(payload[0..4].try_into().ok()?)),
        sample: Sample {
            t_ns: i64::from_le_bytes(payload[4..12].try_into().ok()?),
            value: f64::from_bits(u64::from_le_bytes(payload[12..20].try_into().ok()?)),
        },
    })
}

/// Decodes a complete batch payload into samples.
pub fn decode_batch(payload: &[u8]) -> Result<Vec<FramedSample>, FrameError> {
    let len = payload.len();
    if len == 0 || len % SAMPLE_PAYLOAD_LEN as usize != 0 {
        return Err(FrameError::Malformed {
            len: u32::try_from(len).unwrap_or(u32::MAX),
        });
    }
    let mut samples = Vec::with_capacity(len / SAMPLE_PAYLOAD_LEN as usize);
    for chunk in payload.chunks_exact(SAMPLE_PAYLOAD_LEN as usize) {
        samples.push(decode_sample(chunk).ok_or(FrameError::Malformed {
            len: u32::try_from(len).unwrap_or(u32::MAX),
        })?);
    }
    Ok(samples)
}
