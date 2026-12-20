//! Reduce a failing crash schedule to a replayable operation sequence.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Component, Path};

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

/// Return false when a kept read or sync has no live write of the same path.
///
/// `Crash` drops unsynced paths. A later `Read` or `Sync` is valid only when a
/// durable copy remains or a new `Write` occurs.
pub fn file_dependencies_hold(events: &[CrashEvent]) -> bool {
    let mut live = std::collections::BTreeSet::new();
    let mut durable = std::collections::BTreeSet::new();
    for event in events {
        match event {
            CrashEvent::Write { path, .. } => {
                live.insert(path.as_str());
            }
            CrashEvent::Sync { path } => {
                if !live.contains(path.as_str()) {
                    return false;
                }
                durable.insert(path.as_str());
            }
            CrashEvent::Read { path } => {
                if !live.contains(path.as_str()) {
                    return false;
                }
            }
            CrashEvent::Crash => {
                live = durable.clone();
            }
            CrashEvent::Recover => {}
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
            if file_dependencies_hold(&candidate) && fails(&candidate).as_ref() == Some(&signature)
            {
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

fn local_name(path: &str) -> io::Result<&str> {
    let mut components = Path::new(path).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(name)), None) => name
            .to_str()
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "path is not utf-8")),
        _ => Err(io::Error::new(
            ErrorKind::InvalidInput,
            "crash replay paths must be a single local name",
        )),
    }
}

/// Replay `events` under `root` and return the live file image.
///
/// Unsynced writes disappear on `Crash`. Durable bytes are restored from the
/// last successful `Sync` of that path.
pub fn replay_crash_schedule(
    root: &Path,
    events: &[CrashEvent],
) -> io::Result<BTreeMap<String, Vec<u8>>> {
    let mut live = BTreeMap::new();
    let mut durable = BTreeMap::new();
    for event in events {
        match event {
            CrashEvent::Write { path, bytes } => {
                fs::write(root.join(local_name(path)?), bytes)?;
                live.insert(path.clone(), bytes.clone());
            }
            CrashEvent::Sync { path } => {
                if let Some(bytes) = live.get(path) {
                    fs::File::open(root.join(local_name(path)?))?.sync_all()?;
                    durable.insert(path.clone(), bytes.clone());
                }
            }
            CrashEvent::Crash => restore_durable(root, &mut live, &durable)?,
            CrashEvent::Recover => {}
            CrashEvent::Read { path } => {
                let _ = fs::read(root.join(local_name(path)?))?;
            }
        }
    }
    Ok(live)
}

fn restore_durable(
    root: &Path,
    live: &mut BTreeMap<String, Vec<u8>>,
    durable: &BTreeMap<String, Vec<u8>>,
) -> io::Result<()> {
    let paths: Vec<String> = live.keys().cloned().collect();
    for path in paths {
        let file = root.join(local_name(&path)?);
        if let Some(bytes) = durable.get(&path) {
            fs::write(&file, bytes)?;
            live.insert(path, bytes.clone());
        } else {
            match fs::remove_file(&file) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            live.remove(&path);
        }
    }
    Ok(())
}
