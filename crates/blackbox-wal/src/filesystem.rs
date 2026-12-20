//! Record and replay WAL storage calls by operation index.

use crate::{AppendIo, RepairIo};
use std::{collections::BTreeMap, io, io::ErrorKind};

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

/// A deterministic fault injected at one operation index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InjectedFault {
    /// Accept only the first `written` bytes of a write.
    ShortWrite { written: usize },
    /// Fail the call and leave the backend unchanged.
    Fail { kind: ErrorKind },
}

/// Forwards storage calls to `inner` while recording each outcome.
pub struct RecordingIo<B> {
    inner: B,
    faults: BTreeMap<usize, InjectedFault>,
    sequence: CallSequence,
}

impl<B> RecordingIo<B> {
    /// Records calls against `inner` with no injected faults.
    pub fn new(inner: B) -> Self {
        Self {
            inner,
            faults: BTreeMap::new(),
            sequence: CallSequence::default(),
        }
    }

    /// Injects `fault` when the call index equals `index`.
    pub fn inject(&mut self, index: usize, fault: InjectedFault) {
        self.faults.insert(index, fault);
    }

    /// Returns the sequence recorded so far.
    pub fn sequence(&self) -> &CallSequence {
        &self.sequence
    }

    /// Returns a mutable reference to the wrapped backend.
    pub fn inner_mut(&mut self) -> &mut B {
        &mut self.inner
    }

    fn fault_at(&self) -> Option<InjectedFault> {
        self.faults.get(&self.sequence.len()).copied()
    }
}

impl<B: RepairIo> RepairIo for RecordingIo<B> {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        let call = StorageCall::ReadSnapshot;
        if let Some(InjectedFault::Fail { kind }) = self.fault_at() {
            self.sequence.push(call, CallResult::Failed(kind));
            return Err(kind.into());
        }
        match self.inner.read_snapshot() {
            Ok(bytes) => {
                self.sequence
                    .push(call, CallResult::Snapshot(bytes.clone()));
                Ok(bytes)
            }
            Err(error) => {
                self.sequence.push(call, CallResult::Failed(error.kind()));
                Err(error)
            }
        }
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        let call = StorageCall::Truncate { len };
        if let Some(InjectedFault::Fail { kind }) = self.fault_at() {
            self.sequence.push(call, CallResult::Failed(kind));
            return Err(kind.into());
        }
        match self.inner.truncate(len) {
            Ok(()) => {
                self.sequence.push(call, CallResult::Ok);
                Ok(())
            }
            Err(error) => {
                self.sequence.push(call, CallResult::Failed(error.kind()));
                Err(error)
            }
        }
    }

    fn sync(&mut self) -> io::Result<()> {
        let call = StorageCall::Sync;
        if let Some(InjectedFault::Fail { kind }) = self.fault_at() {
            self.sequence.push(call, CallResult::Failed(kind));
            return Err(kind.into());
        }
        match self.inner.sync() {
            Ok(()) => {
                self.sequence.push(call, CallResult::Ok);
                Ok(())
            }
            Err(error) => {
                self.sequence.push(call, CallResult::Failed(error.kind()));
                Err(error)
            }
        }
    }
}

impl<B: AppendIo> AppendIo for RecordingIo<B> {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let call = StorageCall::WriteAtEnd {
            bytes: bytes.to_vec(),
        };
        let payload = match self.fault_at() {
            Some(InjectedFault::Fail { kind }) => {
                self.sequence.push(call, CallResult::Failed(kind));
                return Err(kind.into());
            }
            Some(InjectedFault::ShortWrite { written }) if written < bytes.len() => {
                &bytes[..written]
            }
            _ => bytes,
        };
        match self.inner.write_at_end(payload) {
            Ok(wrote) => {
                self.sequence.push(call, CallResult::Wrote(wrote));
                Ok(wrote)
            }
            Err(error) => {
                self.sequence.push(call, CallResult::Failed(error.kind()));
                Err(error)
            }
        }
    }
}

/// A replay could not apply the next recorded call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// The live call does not match the recorded call at `index`.
    OrderMismatch {
        index: usize,
        expected: StorageCall,
        actual: StorageCall,
    },
    /// The live session issued a call after the recorded sequence ended.
    Exhausted { index: usize },
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OrderMismatch { index, .. } => {
                write!(
                    f,
                    "storage call at index {index} does not match the recording"
                )
            }
            Self::Exhausted { index } => {
                write!(f, "storage call at index {index} is past the recording")
            }
        }
    }
}

impl std::error::Error for ReplayError {}

/// Replays a recorded sequence against `inner` and checks each operation index.
pub struct ReplayIo<B> {
    inner: B,
    sequence: CallSequence,
    index: usize,
}

impl<B> ReplayIo<B> {
    /// Replays `sequence` against `inner` starting at operation index zero.
    pub fn new(inner: B, sequence: CallSequence) -> Self {
        Self {
            inner,
            sequence,
            index: 0,
        }
    }

    /// Returns the next operation index that replay will check.
    pub fn index(&self) -> usize {
        self.index
    }

    fn expect(&self, actual: StorageCall) -> Result<RecordedCall, ReplayError> {
        let Some(recorded) = self.sequence.calls().get(self.index) else {
            return Err(ReplayError::Exhausted { index: self.index });
        };
        if recorded.call != actual {
            return Err(ReplayError::OrderMismatch {
                index: self.index,
                expected: recorded.call.clone(),
                actual,
            });
        }
        Ok(recorded.clone())
    }

    fn reject(error: ReplayError) -> io::Error {
        io::Error::new(ErrorKind::InvalidInput, error)
    }
}

impl<B: RepairIo> RepairIo for ReplayIo<B> {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        let recorded = self
            .expect(StorageCall::ReadSnapshot)
            .map_err(Self::reject)?;
        self.index += 1;
        match recorded.result {
            CallResult::Failed(kind) => Err(kind.into()),
            CallResult::Snapshot(_) => self.inner.read_snapshot(),
            _ => Err(ErrorKind::InvalidData.into()),
        }
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        let recorded = self
            .expect(StorageCall::Truncate { len })
            .map_err(Self::reject)?;
        self.index += 1;
        match recorded.result {
            CallResult::Failed(kind) => Err(kind.into()),
            CallResult::Ok => self.inner.truncate(len),
            _ => Err(ErrorKind::InvalidData.into()),
        }
    }

    fn sync(&mut self) -> io::Result<()> {
        let recorded = self.expect(StorageCall::Sync).map_err(Self::reject)?;
        self.index += 1;
        match recorded.result {
            CallResult::Failed(kind) => Err(kind.into()),
            CallResult::Ok => self.inner.sync(),
            _ => Err(ErrorKind::InvalidData.into()),
        }
    }
}

impl<B: AppendIo> AppendIo for ReplayIo<B> {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let recorded = self
            .expect(StorageCall::WriteAtEnd {
                bytes: bytes.to_vec(),
            })
            .map_err(Self::reject)?;
        self.index += 1;
        match recorded.result {
            CallResult::Failed(kind) => Err(kind.into()),
            CallResult::Wrote(wrote) => {
                let payload = bytes.get(..wrote).unwrap_or(bytes);
                let actual = self.inner.write_at_end(payload)?;
                if actual == wrote {
                    Ok(wrote)
                } else {
                    Err(ErrorKind::InvalidData.into())
                }
            }
            _ => Err(ErrorKind::InvalidData.into()),
        }
    }
}
