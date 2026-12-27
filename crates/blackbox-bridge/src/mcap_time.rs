//! Distinct MCAP recording and source timestamps.

use crate::mcapin::{import_mcap, McapInError};
use crate::mcapout::{export_mcap, McapChannel, McapOutError};
use blackbox_engine::engine::Engine;
use blackbox_engine::snapshot::Snapshot;
use blackbox_wal::{AppendIo, ChannelKey, SeriesCatalog, SeriesId, WalAppender};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};

/// Clock domain stored in `Sample.t_ns` after MCAP import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryClock {
    /// MCAP `log_time`, the recording clock.
    LogTime,
}

/// Timestamp used by the query engine.
pub const QUERY_CLOCK: QueryClock = QueryClock::LogTime;

/// Recording and source timestamps retained for one imported sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageClock {
    pub series: SeriesId,
    pub log_time: u64,
    pub publish_time: u64,
}

/// An MCAP timestamp retention step could not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McapTimeError {
    Import(McapInError),
    Export(McapOutError),
    MissingClock { series: SeriesId, log_time: u64 },
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], McapInError> {
        let end = self.pos.checked_add(n).ok_or(McapInError::Truncated)?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or(McapInError::Truncated)?;
        self.pos = end;
        Ok(slice)
    }

    fn u16(&mut self) -> Result<u16, McapInError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, McapInError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, McapInError> {
        let mut raw = [0u8; 8];
        raw.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(raw))
    }

    fn string(&mut self) -> Result<String, McapInError> {
        let n = self.u32()? as usize;
        let bytes = self.take(n)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| McapInError::Malformed)
    }

    fn skip_bytes32(&mut self) -> Result<(), McapInError> {
        let n = self.u32()? as usize;
        self.take(n)?;
        Ok(())
    }

    fn metadata(&mut self) -> Result<Vec<(String, String)>, McapInError> {
        let n = self.u32()? as usize;
        let body = self.take(n)?;
        let mut inner = Cursor {
            bytes: body,
            pos: 0,
        };
        let mut pairs = Vec::new();
        while inner.remaining() > 0 {
            pairs.push((inner.string()?, inner.string()?));
        }
        Ok(pairs)
    }
}

struct PendingClock {
    channel_id: u16,
    log_time: u64,
    publish_time: u64,
}

fn parse_channel_key(body: &[u8]) -> Result<(u16, ChannelKey), McapInError> {
    let mut cur = Cursor {
        bytes: body,
        pos: 0,
    };
    let id = cur.u16()?;
    let _schema_id = cur.u16()?;
    let topic = cur.string()?;
    let _encoding = cur.string()?;
    let metadata = cur.metadata()?;
    let tags: Vec<(&str, &str)> = metadata
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let key = ChannelKey::new(&topic, &tags).map_err(|_| McapInError::DuplicateMetadata)?;
    Ok((id, key))
}

fn parse_pending_clock(body: &[u8]) -> Result<PendingClock, McapInError> {
    let mut cur = Cursor {
        bytes: body,
        pos: 0,
    };
    let channel_id = cur.u16()?;
    let _sequence = cur.u32()?;
    Ok(PendingClock {
        channel_id,
        log_time: cur.u64()?,
        publish_time: cur.u64()?,
    })
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn unpack_chunk(body: &[u8]) -> Result<&[u8], McapInError> {
    let mut cur = Cursor {
        bytes: body,
        pos: 0,
    };
    let _start = cur.u64().map_err(|_| McapInError::TruncatedChunk)?;
    let _end = cur.u64().map_err(|_| McapInError::TruncatedChunk)?;
    let uncompressed = cur.u64().map_err(|_| McapInError::TruncatedChunk)?;
    let crc = cur.u32().map_err(|_| McapInError::TruncatedChunk)?;
    let compression = cur.string().map_err(|_| McapInError::TruncatedChunk)?;
    if !compression.is_empty() {
        return Err(McapInError::UnsupportedCompression);
    }
    let n = cur.u64().map_err(|_| McapInError::TruncatedChunk)? as usize;
    let records = cur.take(n).map_err(|_| McapInError::TruncatedChunk)?;
    if records.len() as u64 != uncompressed {
        return Err(McapInError::TruncatedChunk);
    }
    if crc != 0 && crc32_ieee(records) != crc {
        return Err(McapInError::Malformed);
    }
    Ok(records)
}

fn read_record<'a>(cur: &mut Cursor<'a>) -> Result<(u8, &'a [u8]), McapInError> {
    let opcode = cur.take(1).map_err(|_| McapInError::Truncated)?[0];
    let len = cur.u64()? as usize;
    let body = if opcode == 0x06 {
        cur.take(len).map_err(|_| McapInError::TruncatedChunk)?
    } else {
        cur.take(len)?
    };
    Ok((opcode, body))
}

fn walk_clocks(
    bytes: &[u8],
    channels: &mut HashMap<u16, ChannelKey>,
    clocks: &mut Vec<PendingClock>,
    in_chunk: bool,
) -> Result<(), McapInError> {
    let mut cur = Cursor { bytes, pos: 0 };
    while cur.remaining() > 0 {
        let (opcode, body) = read_record(&mut cur)?;
        match opcode {
            0x03 => {
                let mut schema = Cursor {
                    bytes: body,
                    pos: 0,
                };
                let _id = schema.u16()?;
                let _name = schema.string()?;
                let _encoding = schema.string()?;
                schema.skip_bytes32()?;
            }
            0x04 => {
                let (id, key) = parse_channel_key(body)?;
                channels.insert(id, key);
            }
            0x05 => clocks.push(parse_pending_clock(body)?),
            0x06 if in_chunk => return Err(McapInError::Malformed),
            0x06 => walk_clocks(unpack_chunk(body)?, channels, clocks, true)?,
            _ => {}
        }
    }
    Ok(())
}

const MAGIC: &[u8] = b"\x89MCAP0\r\n";

fn read_pending(
    bytes: &[u8],
) -> Result<(HashMap<u16, ChannelKey>, Vec<PendingClock>), McapInError> {
    if bytes.len() < 8 || &bytes[..8] != MAGIC {
        return Err(McapInError::Magic);
    }
    let trailer = bytes.len() >= 16 && &bytes[bytes.len() - 8..] == MAGIC;
    let end = if trailer {
        bytes.len() - 8
    } else {
        bytes.len()
    };
    let mut cur = Cursor {
        bytes: &bytes[8..end],
        pos: 0,
    };
    let (opcode, _) = read_record(&mut cur)?;
    if opcode != 0x01 {
        return Err(McapInError::Malformed);
    }
    let data_start = cur.pos;
    let mut saw_end = false;
    while cur.remaining() > 0 {
        let (opcode, _) = read_record(&mut cur)?;
        if opcode == 0x0f {
            saw_end = true;
            break;
        }
        if opcode == 0x02 {
            return Err(McapInError::Malformed);
        }
    }
    if !saw_end {
        return Err(McapInError::Truncated);
    }
    if !trailer {
        return Err(McapInError::Magic);
    }
    let data = &bytes[8 + data_start..8 + cur.pos];
    let mut channels = HashMap::new();
    let mut clocks = Vec::new();
    walk_clocks(data, &mut channels, &mut clocks, false)?;
    Ok((channels, clocks))
}

fn bind_clocks(
    channels: &HashMap<u16, ChannelKey>,
    pending: Vec<PendingClock>,
    catalog: &SeriesCatalog<'_, impl AppendIo + ?Sized>,
) -> Result<Vec<MessageClock>, McapTimeError> {
    let mut clocks = Vec::new();
    for clock in pending {
        let key = channels
            .get(&clock.channel_id)
            .ok_or(McapTimeError::Import(McapInError::Malformed))?;
        let series = catalog
            .get(key)
            .ok_or(McapTimeError::Import(McapInError::Catalog))?;
        clocks.push(MessageClock {
            series,
            log_time: clock.log_time,
            publish_time: clock.publish_time,
        });
    }
    Ok(clocks)
}

/// Import an MCAP recording and retain both clock domains.
///
/// Query samples keep `log_time`. `publish_time` is returned for later export.
/// A chunk inside a chunk is refused with `McapInError::Malformed`.
pub fn import_mcap_retaining_clocks<R, C, B>(
    mut input: R,
    catalog: &mut SeriesCatalog<'_, C>,
    engine: &Engine,
    wal: &mut WalAppender<'_, B>,
) -> Result<(usize, Vec<MessageClock>), McapTimeError>
where
    R: Read,
    C: AppendIo + ?Sized,
    B: AppendIo + ?Sized,
{
    let mut bytes = Vec::new();
    input
        .read_to_end(&mut bytes)
        .map_err(|_| McapTimeError::Import(McapInError::Io))?;
    let (channels, pending) = read_pending(&bytes).map_err(McapTimeError::Import)?;
    let n = import_mcap(bytes.as_slice(), catalog, engine, wal).map_err(McapTimeError::Import)?;
    Ok((n, bind_clocks(&channels, pending, catalog)?))
}

fn clock_queues(clocks: &[MessageClock]) -> HashMap<(SeriesId, u64), VecDeque<u64>> {
    let mut queues = HashMap::new();
    for clock in clocks {
        queues
            .entry((clock.series, clock.log_time))
            .or_insert_with(VecDeque::new)
            .push_back(clock.publish_time);
    }
    queues
}

fn restore_publish_times(
    recording: &mut [u8],
    channels: &[McapChannel],
    clocks: &[MessageClock],
) -> Result<(), McapTimeError> {
    let mut queues = clock_queues(clocks);
    let mut pos = 8usize;
    while pos + 9 <= recording.len() {
        let opcode = recording[pos];
        let len_bytes: [u8; 8] = recording[pos + 1..pos + 9]
            .try_into()
            .map_err(|_| McapTimeError::Export(McapOutError::Io))?;
        let len = u64::from_le_bytes(len_bytes) as usize;
        let body = pos + 9;
        if opcode == 0x05 && body + 22 <= recording.len() {
            restore_one(recording, body, channels, &mut queues)?;
        }
        pos += 9 + len;
        if opcode == 0x02 {
            break;
        }
    }
    Ok(())
}

/// Export a snapshot and write retained `publish_time` values back to MCAP.
///
/// `log_time` stays the query timestamp taken from each sample.
pub fn export_mcap_retaining_clocks<W: Write>(
    mut output: W,
    snapshot: &Snapshot,
    channels: &[McapChannel],
    clocks: &[MessageClock],
) -> Result<usize, McapTimeError> {
    let mut recording = Vec::new();
    let n = export_mcap(&mut recording, snapshot, channels).map_err(McapTimeError::Export)?;
    restore_publish_times(&mut recording, channels, clocks)?;
    output
        .write_all(&recording)
        .and_then(|()| output.flush())
        .map_err(|_| McapTimeError::Export(McapOutError::Io))?;
    Ok(n)
}

fn restore_one(
    recording: &mut [u8],
    body: usize,
    channels: &[McapChannel],
    queues: &mut HashMap<(SeriesId, u64), VecDeque<u64>>,
) -> Result<(), McapTimeError> {
    let channel_id = u16::from_le_bytes([recording[body], recording[body + 1]]);
    let mut log_raw = [0u8; 8];
    log_raw.copy_from_slice(&recording[body + 6..body + 14]);
    let log_time = u64::from_le_bytes(log_raw);
    let series = channels
        .get((channel_id as usize).saturating_sub(1))
        .ok_or(McapTimeError::Export(McapOutError::ChannelLimit))?
        .series;
    let publish_time = queues
        .get_mut(&(series, log_time))
        .and_then(VecDeque::pop_front)
        .ok_or(McapTimeError::MissingClock { series, log_time })?;
    recording[body + 14..body + 22].copy_from_slice(&publish_time.to_le_bytes());
    Ok(())
}
