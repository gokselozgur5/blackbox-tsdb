//! Record and replay WAL storage calls by operation index.

use std::io::ErrorKind;

/// One storage operation issued against a WAL backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageCall {
    /// Read the entire WAL image.
    ReadSnapshot,
    /// Append `bytes` at the current end of the WAL.
    WriteAtEnd { bytes: Vec<u8> },
    /// Shorten the WAL to `len` bytes.
    Truncate { len: u64 },
    /// Flush pending writes to durable storage.
    Sync,
}

/// Outcome captured for one recorded storage call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallResult {
    /// Bytes returned by a snapshot read.
    Snapshot(Vec<u8>),
    /// Number of bytes accepted by a write.
    Wrote(usize),
    /// A truncate or sync completed.
    Ok,
    /// The call failed with this error kind.
    Failed(ErrorKind),
}
