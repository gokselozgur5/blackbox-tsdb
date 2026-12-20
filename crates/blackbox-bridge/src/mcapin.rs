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
