//! Distinct MCAP recording and source timestamps.

use crate::mcapin::McapInError;
use crate::mcapout::McapOutError;
use blackbox_wal::SeriesId;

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
}
