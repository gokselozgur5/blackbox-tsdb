//! Reduce a failing crash schedule to a replayable operation sequence.

/// A storage operation in a crash schedule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CrashEvent {
    /// Write `bytes` to `path`, replacing any previous contents.
    Write { path: String, bytes: Vec<u8> },
    /// Make the current contents of `path` durable.
    Sync { path: String },
    /// Drop every write that has not been synced.
    Crash,
    /// Resume after a crash with the durable image.
    Recover,
    /// Read the current contents of `path`.
    Read { path: String },
}

/// Failure observed while checking a schedule against an oracle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureSignature {
    /// Stable label for the mismatch class.
    pub kind: String,
    /// Bytes retained from the failing observation.
    pub observed: Vec<u8>,
}

/// A reduced schedule that still produces `signature`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayCase {
    pub events: Vec<CrashEvent>,
    pub signature: FailureSignature,
}
