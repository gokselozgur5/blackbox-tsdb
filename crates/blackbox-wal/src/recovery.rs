use crate::{StorageError, WalFrame, WalHeader, WAL_HEADER_LEN};

/// The action proposed after inspecting an immutable WAL snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryAction {
    /// The file ends at a verified boundary.
    Keep,
    /// Remove an incomplete final frame after the verified prefix.
    TruncateIncompleteFrame,
    /// Remove a complete final frame with a checksum mismatch after the verified prefix.
    TruncateChecksumMismatch,
}

/// The verified byte prefix and proposed recovery action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryScan {
    pub valid_prefix: u64,
    pub action: RecoveryAction,
}

/// Scans a WAL from its file header and reports absolute byte offsets.
///
/// An error carries the failed frame's offset when the tail is ambiguous.
pub fn scan_recovery(bytes: &[u8]) -> Result<RecoveryScan, StorageError> {
    WalHeader::decode(bytes)?;
    let mut offset = WAL_HEADER_LEN;
    while offset < bytes.len() {
        let tail = &bytes[offset..];
        match WalFrame::decode(tail, offset as u64) {
            Ok((_, consumed)) => offset += consumed,
            Err(error) => {
                let action = match error {
                    StorageError::BoundsViolation { .. } => RecoveryAction::TruncateIncompleteFrame,
                    StorageError::CorruptFrame { .. } if frame_len(tail) == Some(tail.len()) => {
                        RecoveryAction::TruncateChecksumMismatch
                    }
                    _ => return Err(error),
                };
                if downstream_is_clear(tail, offset) {
                    return Ok(RecoveryScan {
                        valid_prefix: offset as u64,
                        action,
                    });
                }
                return Err(error);
            }
        }
    }
    Ok(RecoveryScan {
        valid_prefix: offset as u64,
        action: RecoveryAction::Keep,
    })
}

fn frame_len(bytes: &[u8]) -> Option<usize> {
    let &[low, high] = bytes.get(4..)?.first_chunk::<2>()?;
    Some(18 + usize::from(u16::from_le_bytes([low, high])))
}

fn downstream_is_clear(tail: &[u8], offset: usize) -> bool {
    // For torn tails through 256 bytes, cover every downstream offset.
    // Each candidate costs at most the bytes remaining there (255 + ... + 1).
    const MAX_SHORT_TAIL_LEN: usize = 256;
    const MIN_CRC_BUDGET: usize = MAX_SHORT_TAIL_LEN * (MAX_SHORT_TAIL_LEN - 1) / 2;

    // Candidate frames can overlap. Bound total CRC work and refuse repair
    // if the budget runs out before every candidate has been checked.
    let mut budget = tail.len().saturating_mul(4).max(MIN_CRC_BUDGET);
    for start in 1..tail.len() {
        let candidate = &tail[start..];
        // An all-zero header never verifies (the CRC-32C of its zeroed fields is
        // not zero), so zero runs need no CRC work and cost no budget.
        if candidate.starts_with(&[0; 18]) {
            continue;
        }
        let Some(len) = frame_len(candidate).filter(|&len| len <= candidate.len()) else {
            continue;
        };
        let Some(remaining) = budget.checked_sub(len) else {
            return false;
        };
        budget = remaining;
        if WalFrame::decode(candidate, (offset + start) as u64).is_ok() {
            return false;
        }
    }
    true
}

/// A verified snapshot bound to the backend from which it was read.
#[derive(Debug)]
pub struct RepairPlan<'a, B: ?Sized> {
    backend: &'a mut B,
    snapshot: Vec<u8>,
    scan: RecoveryScan,
}

/// A failure to plan or apply a verified tail repair.
#[derive(Debug, PartialEq, Eq)]
pub enum RepairError {
    Io(std::io::ErrorKind),
    InvalidWal(StorageError),
    StalePlan,
    UnexpectedReopenedWal,
}

impl From<std::io::Error> for RepairError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// Reads and scans the entire WAL without mutating it.
pub fn plan_repair<B: crate::RepairIo + ?Sized>(
    backend: &mut B,
) -> Result<RepairPlan<'_, B>, RepairError> {
    let snapshot = backend.read_snapshot()?;
    let scan = scan_recovery(&snapshot).map_err(RepairError::InvalidWal)?;
    Ok(RepairPlan {
        backend,
        snapshot,
        scan,
    })
}

impl<B: ?Sized> RepairPlan<'_, B> {
    /// Returns the proposed action and verified boundary.
    pub fn scan(&self) -> RecoveryScan {
        self.scan
    }

    /// Returns the bytes after the verified prefix in the planned snapshot.
    pub fn rejected_suffix_len(&self) -> u64 {
        self.snapshot.len() as u64 - self.scan.valid_prefix
    }

    /// Returns the verified prefix of the planned snapshot.
    pub fn verified_prefix(&self) -> &[u8] {
        &self.snapshot[..self.scan.valid_prefix as usize]
    }
}

impl<B: crate::RepairIo + ?Sized> RepairPlan<'_, B> {
    /// Revalidates the source, applies any truncation, and returns the recovered WAL.
    ///
    /// A sync or readback error can occur after truncation has taken effect.
    pub fn apply(self) -> Result<Vec<u8>, RepairError> {
        let current = self.backend.read_snapshot()?;
        if current != self.snapshot {
            return Err(RepairError::StalePlan);
        }
        let needs_truncation = self.scan.action != RecoveryAction::Keep;
        if !needs_truncation && !self.backend.repair_sync_required() {
            return Ok(current);
        }
        drop(current);

        if needs_truncation {
            self.backend.truncate(self.scan.valid_prefix)?;
        }
        self.backend.sync()?;
        let reopened = self.backend.read_snapshot()?;
        if reopened != self.snapshot[..self.scan.valid_prefix as usize] {
            return Err(RepairError::UnexpectedReopenedWal);
        }
        Ok(reopened)
    }
}
