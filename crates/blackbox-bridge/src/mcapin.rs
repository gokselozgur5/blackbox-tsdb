//! MCAP import into catalog registrations and engine writes.

use blackbox_engine::{engine::Engine, snapshot::Snapshot};
use blackbox_wal::{AppendIo, ChannelKey, Sample, SeriesCatalog, WalAppender};
use std::collections::hash_map::{Entry, HashMap};
use std::io::Read;

/// An MCAP import could not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McapInError {
    Io,
    Magic,
    Truncated,
    Malformed,
    MissingSchema { schema_id: u16 },
    TruncatedChunk,
    UnsupportedCompression,
    InvalidPayload,
    TimestampOverflow { log_time: u64 },
    DuplicateMetadata,
    OutOfOrder { channel_id: u16, log_time: u64 },
    HeadFull { channel_id: u16, log_time: u64 },
    Catalog,
    Write,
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

    fn bytes32(&mut self) -> Result<&'a [u8], McapInError> {
        let n = self.u32()? as usize;
        self.take(n)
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct Schema {
    id: u16,
    name: String,
    encoding: String,
    data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Channel {
    id: u16,
    schema_id: u16,
    topic: String,
    encoding: String,
    metadata: Vec<(String, String)>,
}

struct Message {
    channel_id: u16,
    log_time: u64,
    data: Vec<u8>,
}

fn parse_schema(body: &[u8]) -> Result<Schema, McapInError> {
    let mut cur = Cursor {
        bytes: body,
        pos: 0,
    };
    let id = cur.u16()?;
    if id == 0 {
        return Err(McapInError::Malformed);
    }
    Ok(Schema {
        id,
        name: cur.string()?,
        encoding: cur.string()?,
        data: cur.bytes32()?.to_vec(),
    })
}

fn parse_channel(body: &[u8]) -> Result<Channel, McapInError> {
    let mut cur = Cursor {
        bytes: body,
        pos: 0,
    };
    Ok(Channel {
        id: cur.u16()?,
        schema_id: cur.u16()?,
        topic: cur.string()?,
        encoding: cur.string()?,
        metadata: cur.metadata()?,
    })
}

fn parse_message(body: &[u8]) -> Result<Message, McapInError> {
    let mut cur = Cursor {
        bytes: body,
        pos: 0,
    };
    let channel_id = cur.u16()?;
    let _sequence = cur.u32()?;
    let log_time = cur.u64()?;
    let _publish_time = cur.u64()?;
    Ok(Message {
        channel_id,
        log_time,
        data: body[cur.pos..].to_vec(),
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

const MAGIC: &[u8] = b"\x89MCAP0\r\n";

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

fn walk_records(
    bytes: &[u8],
    schemas: &mut HashMap<u16, Schema>,
    channels: &mut HashMap<u16, Channel>,
    messages: &mut Vec<Message>,
    in_chunk: bool,
) -> Result<(), McapInError> {
    let mut cur = Cursor { bytes, pos: 0 };
    while cur.remaining() > 0 {
        let (opcode, body) = read_record(&mut cur)?;
        match opcode {
            0x03 => insert_schema(schemas, parse_schema(body)?)?,
            0x04 => insert_channel(channels, parse_channel(body)?)?,
            0x05 => messages.push(parse_message(body)?),
            0x06 if in_chunk => return Err(McapInError::Malformed),
            0x06 => walk_records(unpack_chunk(body)?, schemas, channels, messages, true)?,
            _ => {}
        }
    }
    Ok(())
}

fn insert_schema(schemas: &mut HashMap<u16, Schema>, schema: Schema) -> Result<(), McapInError> {
    match schemas.get(&schema.id) {
        Some(prev) if prev != &schema => Err(McapInError::Malformed),
        Some(_) => Ok(()),
        None => {
            schemas.insert(schema.id, schema);
            Ok(())
        }
    }
}

fn insert_channel(
    channels: &mut HashMap<u16, Channel>,
    channel: Channel,
) -> Result<(), McapInError> {
    match channels.get(&channel.id) {
        Some(prev) if prev != &channel => Err(McapInError::Malformed),
        Some(_) => Ok(()),
        None => {
            channels.insert(channel.id, channel);
            Ok(())
        }
    }
}

struct Recording {
    schemas: HashMap<u16, Schema>,
    channels: HashMap<u16, Channel>,
    messages: Vec<Message>,
}

fn parse_recording(bytes: &[u8]) -> Result<Recording, McapInError> {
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
    let data = &bytes[8 + data_start..8 + cur.pos];
    let mut saw_footer = false;
    while cur.remaining() > 0 {
        let (opcode, _) = read_record(&mut cur)?;
        if opcode == 0x02 {
            saw_footer = true;
            break;
        }
    }
    if !saw_footer || cur.remaining() != 0 {
        return Err(McapInError::Malformed);
    }
    if !trailer {
        return Err(McapInError::Magic);
    }
    let mut schemas = HashMap::new();
    let mut channels = HashMap::new();
    let mut messages = Vec::new();
    walk_records(data, &mut schemas, &mut channels, &mut messages, false)?;
    for channel in channels.values() {
        if channel.schema_id != 0 && !schemas.contains_key(&channel.schema_id) {
            return Err(McapInError::MissingSchema {
                schema_id: channel.schema_id,
            });
        }
    }
    for message in &messages {
        if !channels.contains_key(&message.channel_id) {
            return Err(McapInError::Malformed);
        }
    }
    Ok(Recording {
        schemas,
        channels,
        messages,
    })
}

fn channel_key(channel: &Channel) -> Result<ChannelKey, McapInError> {
    let tags: Vec<(&str, &str)> = channel
        .metadata
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    ChannelKey::new(&channel.topic, &tags).map_err(|_| McapInError::DuplicateMetadata)
}

fn sample_from_message(message: &Message) -> Result<Sample, McapInError> {
    let t_ns = i64::try_from(message.log_time).map_err(|_| McapInError::TimestampOverflow {
        log_time: message.log_time,
    })?;
    let raw: [u8; 8] = message
        .data
        .as_slice()
        .try_into()
        .map_err(|_| McapInError::InvalidPayload)?;
    Ok(Sample {
        t_ns,
        value: f64::from_le_bytes(raw),
    })
}

fn ensure_ordered<'a>(
    planned: &'a [(u16, ChannelKey)],
    messages: &[Message],
    mut last: HashMap<&'a ChannelKey, i64>,
) -> Result<(), McapInError> {
    let keys: HashMap<u16, &ChannelKey> = planned.iter().map(|(id, key)| (*id, key)).collect();
    for message in messages {
        let key = *keys
            .get(&message.channel_id)
            .ok_or(McapInError::Malformed)?;
        let log_time = message.log_time;
        let t_ns =
            i64::try_from(log_time).map_err(|_| McapInError::TimestampOverflow { log_time })?;
        let previous = last.insert(key, t_ns);
        if previous.is_some_and(|previous| t_ns < previous) {
            return Err(McapInError::OutOfOrder {
                channel_id: message.channel_id,
                log_time: message.log_time,
            });
        }
    }
    Ok(())
}

/// Replays the series and sample admission of `Head::append` in file order.
fn ensure_fits<C: AppendIo + ?Sized>(
    planned: &[(u16, ChannelKey)],
    messages: &[Message],
    catalog: &SeriesCatalog<'_, C>,
    snapshot: &Snapshot,
) -> Result<(), McapInError> {
    let keys: HashMap<u16, &ChannelKey> = planned.iter().map(|(id, key)| (*id, key)).collect();
    let per = snapshot.samples_per_series();
    let mut free = snapshot.free_series();
    let mut rooms: HashMap<&ChannelKey, usize> = HashMap::new();
    for message in messages {
        let channel_id = message.channel_id;
        let key = *keys.get(&channel_id).ok_or(McapInError::Malformed)?;
        let full = McapInError::HeadFull {
            channel_id,
            log_time: message.log_time,
        };
        let room = match rooms.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let held = catalog.get(key).and_then(|series| snapshot.held(series));
                let room = match held {
                    Some(n) => per.saturating_sub(n),
                    None => {
                        free = free.checked_sub(1).ok_or_else(|| full.clone())?;
                        per
                    }
                };
                entry.insert(room)
            }
        };
        *room = room.checked_sub(1).ok_or(full)?;
    }
    Ok(())
}

/// Import an MCAP recording through catalog registration and engine writes.
///
/// The recording is fully validated before any catalog or sample write.
/// Channel identity is the topic plus metadata tags.
/// A chunk inside a chunk is refused with [`McapInError::Malformed`].
///
/// Messages of one channel identity must not go back in `log_time`, in file
/// order; equal times are accepted. A violation is reported as
/// [`McapInError::OutOfOrder`]. The same applies to a message older than the
/// last timestamp the engine holds for its series. A channel key that the
/// catalog cannot store is refused with [`McapInError::Catalog`]. Both are
/// reported before any catalog or sample write.
///
/// A recording that needs more series, or more samples in one series, than the
/// head has room for at the start of the import is refused with
/// [`McapInError::HeadFull`], naming the first message that does not fit, before
/// any catalog or sample write. The byte budget of the head, a failed
/// allocation and a failed log write can still stop an import after writes.
pub fn import_mcap<R, C, B>(
    mut input: R,
    catalog: &mut SeriesCatalog<'_, C>,
    engine: &Engine,
    wal: &mut WalAppender<'_, B>,
) -> Result<usize, McapInError>
where
    R: Read,
    C: AppendIo + ?Sized,
    B: AppendIo + ?Sized,
{
    let mut bytes = Vec::new();
    input.read_to_end(&mut bytes).map_err(|_| McapInError::Io)?;
    let recording = parse_recording(&bytes)?;
    let mut planned = Vec::new();
    let mut channel_ids: Vec<u16> = recording.channels.keys().copied().collect();
    channel_ids.sort_unstable();
    for channel_id in channel_ids {
        let channel = recording
            .channels
            .get(&channel_id)
            .ok_or(McapInError::Malformed)?;
        planned.push((channel.id, channel_key(channel)?));
    }
    let mut samples = Vec::new();
    for message in &recording.messages {
        samples.push((message.channel_id, sample_from_message(message)?));
    }
    let mut last = HashMap::new();
    // Dropped before the first write: a live snapshot makes `append` copy.
    {
        let snapshot = engine.snapshot().map_err(|_| McapInError::Write)?;
        for (_, key) in &planned {
            let series = catalog.get(key);
            if let Some(t_ns) = series.and_then(|series| snapshot.last_timestamp(series)) {
                last.insert(key, t_ns);
            }
        }
        ensure_ordered(&planned, &recording.messages, last)?;
        ensure_fits(&planned, &recording.messages, catalog, &snapshot)?;
    }
    for (_, key) in &planned {
        catalog.check(key).map_err(|_| McapInError::Catalog)?;
    }
    let mut ids = HashMap::new();
    for (channel_id, key) in planned {
        let id = catalog.register(key).map_err(|_| McapInError::Catalog)?;
        ids.insert(channel_id, id);
    }
    for (channel_id, sample) in samples {
        let series = *ids.get(&channel_id).ok_or(McapInError::Malformed)?;
        engine
            .append(wal, series, sample)
            .map_err(|_| McapInError::Write)?;
    }
    Ok(recording.messages.len())
}

pub(crate) struct InspectedChannel {
    pub channel_id: u16,
    pub schema_id: u16,
    pub schema_name: String,
    pub schema_encoding: String,
    pub schema_data: Vec<u8>,
    pub key: ChannelKey,
}

fn inspected_schema(
    recording: &Recording,
    schema_id: u16,
) -> Result<(String, String, Vec<u8>), McapInError> {
    if schema_id == 0 {
        return Ok((String::new(), String::new(), Vec::new()));
    }
    let schema = recording
        .schemas
        .get(&schema_id)
        .ok_or(McapInError::MissingSchema { schema_id })?;
    Ok((
        schema.name.clone(),
        schema.encoding.clone(),
        schema.data.clone(),
    ))
}

pub(crate) type InspectedMcap = (Vec<InspectedChannel>, Vec<(u16, Sample)>);

pub(crate) fn inspect_mcap(bytes: &[u8]) -> Result<InspectedMcap, McapInError> {
    let recording = parse_recording(bytes)?;
    let mut ids: Vec<u16> = recording.channels.keys().copied().collect();
    ids.sort_unstable();
    let mut channels = Vec::new();
    for id in ids {
        let channel = recording.channels.get(&id).ok_or(McapInError::Malformed)?;
        let (schema_name, schema_encoding, schema_data) =
            inspected_schema(&recording, channel.schema_id)?;
        channels.push(InspectedChannel {
            channel_id: channel.id,
            schema_id: channel.schema_id,
            schema_name,
            schema_encoding,
            schema_data,
            key: channel_key(channel)?,
        });
    }
    let mut samples = Vec::new();
    for message in &recording.messages {
        samples.push((message.channel_id, sample_from_message(message)?));
    }
    let planned: Vec<_> = channels
        .iter()
        .map(|channel| (channel.channel_id, channel.key.clone()))
        .collect();
    ensure_ordered(&planned, &recording.messages, HashMap::new())?;
    Ok((channels, samples))
}
