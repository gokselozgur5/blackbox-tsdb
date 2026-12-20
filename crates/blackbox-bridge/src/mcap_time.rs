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
