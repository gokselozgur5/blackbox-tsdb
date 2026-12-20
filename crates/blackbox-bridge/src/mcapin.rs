//! MCAP import into catalog registrations and engine writes.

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
