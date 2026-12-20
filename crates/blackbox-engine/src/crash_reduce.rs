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

/// Return false when a kept read or sync has no preceding write of the same path.
pub fn file_dependencies_hold(events: &[CrashEvent]) -> bool {
    let mut written = std::collections::BTreeSet::new();
    for event in events {
        match event {
            CrashEvent::Write { path, .. } => {
                written.insert(path.as_str());
            }
            CrashEvent::Sync { path } | CrashEvent::Read { path } => {
                if !written.contains(path.as_str()) {
                    return false;
                }
            }
            CrashEvent::Crash | CrashEvent::Recover => {}
        }
    }
    true
}

/// Drop irrelevant events while the original failure signature still appears.
///
/// A candidate removal is kept only when file dependencies remain valid and
/// the oracle reports the same signature. Returns `None` when the input does
/// not fail or already violates file dependencies.
pub fn reduce_crash_schedule(
    events: &[CrashEvent],
    mut fails: impl FnMut(&[CrashEvent]) -> Option<FailureSignature>,
) -> Option<ReplayCase> {
    let signature = fails(events)?;
    if !file_dependencies_hold(events) {
        return None;
    }
    let mut current = events.to_vec();
    let mut changed = true;
    while changed {
        changed = false;
        let mut index = 0;
        while index < current.len() {
            let mut candidate = current.clone();
            candidate.remove(index);
            if file_dependencies_hold(&candidate) && fails(&candidate).as_ref() == Some(&signature) {
                current = candidate;
                changed = true;
            } else {
                index += 1;
            }
        }
    }
    Some(ReplayCase {
        events: current,
        signature,
    })
}
