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
