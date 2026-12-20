//! Distinct MCAP recording and source timestamps.

use crate::mcapin::McapInError;
use crate::mcapout::McapOutError;
use blackbox_wal::{ChannelKey, SeriesId};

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
        let slice = self.bytes.get(self.pos..end).ok_or(McapInError::Truncated)?;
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
