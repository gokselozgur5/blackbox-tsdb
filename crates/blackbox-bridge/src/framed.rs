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
}
