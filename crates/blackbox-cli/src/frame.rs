use blackbox_wal::{Sample, SeriesId};

/// Length-prefixed sample payload: series, timestamp, and IEEE-754 bits.
pub const SAMPLE_PAYLOAD_LEN: u32 = 20;
/// Bytes on the wire for one complete sample frame.
pub const SAMPLE_FRAME_LEN: usize = 4 + SAMPLE_PAYLOAD_LEN as usize;

/// One decoded local ingestion sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IngestSample {
    pub series: SeriesId,
    pub sample: Sample,
}

/// Encodes one length-prefixed sample frame.
pub fn encode_frame(series: SeriesId, sample: Sample) -> [u8; SAMPLE_FRAME_LEN] {
    let mut out = [0; SAMPLE_FRAME_LEN];
    out[..4].copy_from_slice(&SAMPLE_PAYLOAD_LEN.to_le_bytes());
    out[4..8].copy_from_slice(&series.0.to_le_bytes());
    out[8..16].copy_from_slice(&sample.t_ns.to_le_bytes());
    out[16..].copy_from_slice(&sample.value.to_bits().to_le_bytes());
    out
}

/// Decodes a payload after the length prefix has been checked.
pub fn decode_payload(payload: &[u8]) -> Option<IngestSample> {
    let payload: &[u8; SAMPLE_PAYLOAD_LEN as usize] = payload.try_into().ok()?;
    Some(IngestSample {
        series: SeriesId(u32::from_le_bytes(payload[0..4].try_into().ok()?)),
        sample: Sample {
            t_ns: i64::from_le_bytes(payload[4..12].try_into().ok()?),
            value: f64::from_bits(u64::from_le_bytes(payload[12..20].try_into().ok()?)),
        },
    })
}
