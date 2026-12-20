//! Bounded length-prefixed telemetry batch decoder.

use blackbox_engine::engine::Engine;
use blackbox_wal::{AppendIo, Sample, SeriesId, WalAppender};
use std::io::Read;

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
    pending: Option<FrameError>,
}

impl FrameDecoder {
    /// Creates an empty decoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append `chunk` and return samples from newly completed batches.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<FramedSample>, FrameError> {
        if let Some(error) = self.pending.take() {
            return Err(error);
        }
        self.buf.extend_from_slice(chunk);
        self.take_ready()
    }

    /// Surface a truncated final message when leftover bytes remain.
    pub fn finish(&self) -> Result<(), FrameError> {
        if let Some(error) = &self.pending {
            return Err(error.clone());
        }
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
            let len = match self.buf[..FRAME_PREFIX_LEN].try_into() {
                Ok(prefix) => u32::from_le_bytes(prefix),
                Err(_) => return self.fail(samples, FrameError::Malformed { len: 0 }),
            };
            if len > MAX_FRAME_LEN {
                return self.fail(samples, FrameError::Oversized { len });
            }
            let total = FRAME_PREFIX_LEN.saturating_add(len as usize);
            if self.buf.len() < total {
                return Ok(samples);
            }
            match decode_batch(&self.buf[FRAME_PREFIX_LEN..total]) {
                Ok(batch) => samples.extend(batch),
                Err(error) => return self.fail(samples, error),
            }
            self.buf.drain(..total);
        }
    }

    fn fail(
        &mut self,
        samples: Vec<FramedSample>,
        error: FrameError,
    ) -> Result<Vec<FramedSample>, FrameError> {
        if samples.is_empty() {
            Err(error)
        } else {
            self.pending = Some(error);
            Ok(samples)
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
    if len == 0 || !len.is_multiple_of(SAMPLE_PAYLOAD_LEN as usize) {
        return Err(FrameError::Malformed {
            len: u32::try_from(len).unwrap_or(u32::MAX),
        });
    }
    let mut samples = Vec::with_capacity(len / SAMPLE_PAYLOAD_LEN as usize);
    for chunk in payload.as_chunks::<{ SAMPLE_PAYLOAD_LEN as usize }>().0 {
        samples.push(decode_sample(chunk).ok_or(FrameError::Malformed {
            len: u32::try_from(len).unwrap_or(u32::MAX),
        })?);
    }
    Ok(samples)
}

/// Decode framed batches from `input` and write each sample through the engine.
///
/// Complete samples stay durable when a later length or truncation error stops
/// the stream.
pub fn ingest_framed<R: Read, B: AppendIo + ?Sized>(
    mut input: R,
    engine: &Engine,
    wal: &mut WalAppender<'_, B>,
) -> Result<usize, FrameError> {
    let mut decoder = FrameDecoder::new();
    let mut accepted = 0usize;
    let mut chunk = [0u8; 7];
    loop {
        let n = input.read(&mut chunk).map_err(|_| FrameError::Io)?;
        if n == 0 {
            decoder.finish()?;
            return Ok(accepted);
        }
        for sample in decoder.push(&chunk[..n])? {
            engine
                .append(wal, sample.series, sample.sample)
                .map_err(|_| FrameError::Write)?;
            accepted += 1;
        }
    }
}
