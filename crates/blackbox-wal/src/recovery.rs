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
    // Candidate frames can overlap. Bound total CRC work and refuse repair
    // if the budget runs out before every candidate has been checked.
    let mut budget = tail.len().saturating_mul(4);
    for start in 1..tail.len() {
        let candidate = &tail[start..];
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
