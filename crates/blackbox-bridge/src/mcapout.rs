//! MCAP export from engine snapshots.

use blackbox_wal::{ChannelKey, SeriesId};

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
