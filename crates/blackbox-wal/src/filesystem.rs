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

/// A storage call and the outcome observed at its operation index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedCall {
    /// Zero-based index of this call in the recorded sequence.
    pub index: usize,
    /// Operation issued at this index.
    pub call: StorageCall,
    /// Outcome observed for this call.
    pub result: CallResult,
}

/// Ordered log of storage calls captured from one backend session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallSequence {
    calls: Vec<RecordedCall>,
}

impl CallSequence {
    /// Returns the recorded calls in operation-index order.
    pub fn calls(&self) -> &[RecordedCall] {
        &self.calls
    }

    /// Returns the number of recorded calls.
    pub fn len(&self) -> usize {
        self.calls.len()
    }

    /// Returns true when no calls have been recorded.
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty()
    }

    pub(crate) fn push(&mut self, call: StorageCall, result: CallResult) {
        let index = self.calls.len();
        self.calls.push(RecordedCall {
            index,
            call,
            result,
        });
    }
}
