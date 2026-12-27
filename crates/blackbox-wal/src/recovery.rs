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
                if downstream_is_clear(tail) {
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

fn downstream_is_clear(tail: &[u8]) -> bool {
    let crc = TailCrc::new(tail);
    !(1..tail.len()).any(|start| {
        let candidate = &tail[start..];
        frame_len(candidate)
            .filter(|&len| len <= candidate.len())
            .is_some_and(|len| {
                let stored = crc.range(start + 4, start + len).to_le_bytes();
                candidate.starts_with(&stored)
            })
    })
}

/// Raw reflected CRC-32C registers of one tail, without initial value or inversion.
struct TailCrc {
    /// Register after each prefix of the tail.
    prefix: Vec<u32>,
    /// The polynomial 1 advanced over each count of zero bytes.
    shift: Vec<u32>,
}

impl TailCrc {
    fn new(tail: &[u8]) -> Self {
        let (mut prefix, mut shift) = (vec![0], vec![1 << 31]);
        for (i, &byte) in tail.iter().enumerate() {
            prefix.push(step(prefix[i], byte));
            shift.push(step(shift[i], 0));
        }
        Self { prefix, shift }
    }

    /// Returns `crc32c(&tail[a..b])` in constant time.
    fn range(&self, a: usize, b: usize) -> u32 {
        !(multmodp(self.shift[b - a], self.prefix[a] ^ u32::MAX) ^ self.prefix[b])
    }
}

fn step(register: u32, byte: u8) -> u32 {
    (0..8).fold(register ^ u32::from(byte), |r, _| times_x(r))
}

fn times_x(value: u32) -> u32 {
    (value >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(value & 1))
}

/// Multiplies two reflected polynomials modulo the CRC-32C polynomial.
fn multmodp(a: u32, mut b: u32) -> u32 {
    let mut product = 0;
    for bit in (0..32).rev() {
        if a & (1 << bit) != 0 {
            product ^= b;
        }
        b = times_x(b);
    }
    product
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

#[cfg(test)]
mod tests {
    use super::TailCrc;
    use crate::crc32c;

    #[test]
    fn combined_range_crc_matches_direct_crc() {
        let buf: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(151) ^ 0x5a).collect();
        let crc = TailCrc::new(&buf);
        for a in 0..=buf.len() {
            for b in a..=buf.len() {
                assert_eq!(crc.range(a, b), crc32c(&buf[a..b]), "range {a}..{b}");
            }
        }
    }
}
