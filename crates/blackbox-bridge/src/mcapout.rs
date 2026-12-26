//! MCAP export from engine snapshots.

use blackbox_engine::snapshot::Snapshot;
use blackbox_wal::{ChannelKey, Sample, SeriesId};
use std::io::Write;

/// A catalog channel association used when writing MCAP records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McapChannel {
    pub key: ChannelKey,
    pub series: SeriesId,
}

/// An MCAP export could not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McapOutError {
    Io,
    Scan,
    TimestampOverflow { t_ns: i64 },
    ChannelLimit,
}

fn put_u16(buf: &mut Vec<u8>, value: u16) {
    buf.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(buf: &mut Vec<u8>, value: u32) {
    buf.extend_from_slice(&value.to_le_bytes());
}

fn put_u64(buf: &mut Vec<u8>, value: u64) {
    buf.extend_from_slice(&value.to_le_bytes());
}

fn put_str(buf: &mut Vec<u8>, text: &str) {
    put_u32(buf, text.len() as u32);
    buf.extend_from_slice(text.as_bytes());
}

fn write_all<W: Write>(out: &mut W, bytes: &[u8]) -> Result<(), McapOutError> {
    out.write_all(bytes).map_err(|_| McapOutError::Io)
}

fn write_record<W: Write>(out: &mut W, opcode: u8, body: &[u8]) -> Result<(), McapOutError> {
    write_all(out, &[opcode])?;
    write_all(out, &(body.len() as u64).to_le_bytes())?;
    write_all(out, body)
}

const SCHEMA_ID: u16 = 1;

fn header_body() -> Vec<u8> {
    let mut body = Vec::new();
    put_str(&mut body, "");
    put_str(&mut body, "blackbox-mcapout");
    body
}

fn schema_body() -> Vec<u8> {
    let mut body = Vec::new();
    put_u16(&mut body, SCHEMA_ID);
    put_str(&mut body, "f64");
    put_str(&mut body, "");
    put_u32(&mut body, 0);
    body
}

fn channel_body(id: u16, key: &ChannelKey) -> Vec<u8> {
    let mut body = Vec::new();
    put_u16(&mut body, id);
    put_u16(&mut body, SCHEMA_ID);
    put_str(&mut body, key.name());
    put_str(&mut body, "raw");
    let mut meta = Vec::new();
    for (name, value) in key.tags() {
        put_str(&mut meta, name);
        put_str(&mut meta, value);
    }
    put_u32(&mut body, meta.len() as u32);
    body.extend(meta);
    body
}

fn message_body(channel_id: u16, sample: Sample) -> Result<Vec<u8>, McapOutError> {
    let log_time = u64::try_from(sample.t_ns)
        .map_err(|_| McapOutError::TimestampOverflow { t_ns: sample.t_ns })?;
    let mut body = Vec::new();
    put_u16(&mut body, channel_id);
    put_u32(&mut body, 0);
    put_u64(&mut body, log_time);
    put_u64(&mut body, log_time);
    body.extend_from_slice(&sample.value.to_le_bytes());
    Ok(body)
}

fn collect_messages(
    snapshot: &Snapshot,
    channels: &[McapChannel],
) -> Result<Vec<(u16, Sample)>, McapOutError> {
    if channels.len() > u16::MAX as usize {
        return Err(McapOutError::ChannelLimit);
    }
    let mut rows = Vec::new();
    for (index, channel) in channels.iter().enumerate() {
        let channel_id = (index as u16) + 1;
        let samples = snapshot
            .scan(channel.series, i64::MIN, i64::MAX)
            .map_err(|_| McapOutError::Scan)?;
        for sample in samples {
            rows.push((sample.t_ns, channel.series, channel_id, sample));
        }
    }
    rows.sort_by_key(|(t_ns, series, channel_id, _)| (*t_ns, *series, *channel_id));
    Ok(rows
        .into_iter()
        .map(|(_, _, channel_id, sample)| (channel_id, sample))
        .collect())
}

const MAGIC: &[u8] = b"\x89MCAP0\r\n";

/// Write MCAP records for the given snapshot and channel associations.
///
/// Messages are ordered by timestamp and series identifier.
/// Payload bytes are little-endian IEEE-754 binary64 values.
/// Source timestamps are stored as both log_time and publish_time.
/// The writer is flushed before success is returned.
pub fn export_mcap<W: Write>(
    mut output: W,
    snapshot: &Snapshot,
    channels: &[McapChannel],
) -> Result<usize, McapOutError> {
    let messages = collect_messages(snapshot, channels)?;
    write_all(&mut output, MAGIC)?;
    write_record(&mut output, 0x01, &header_body())?;
    if !channels.is_empty() {
        write_record(&mut output, 0x03, &schema_body())?;
        for (index, channel) in channels.iter().enumerate() {
            let id = (index as u16) + 1;
            write_record(&mut output, 0x04, &channel_body(id, &channel.key))?;
        }
    }
    for (channel_id, sample) in &messages {
        write_record(&mut output, 0x05, &message_body(*channel_id, *sample)?)?;
    }
    write_record(&mut output, 0x0f, &0u32.to_le_bytes())?;
    write_record(&mut output, 0x02, &[0u8; 20])?;
    write_all(&mut output, MAGIC)?;
    output.flush().map_err(|_| McapOutError::Io)?;
    Ok(messages.len())
}
