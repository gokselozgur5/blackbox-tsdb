use crate::{StorageError, WalFrame, WalHeader, WAL_HEADER_LEN};

/// The action proposed after inspecting an immutable WAL snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryAction {
    /// The file ends at a verified boundary.
    Keep,
    /// Remove bytes after the verified prefix.
    Truncate,
}

/// The verified byte prefix and proposed recovery action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryScan {
    pub valid_prefix: u64,
    pub action: RecoveryAction,
}

/// Scans a WAL from its file header and reports absolute byte offsets.
pub fn scan_recovery(bytes: &[u8]) -> Result<RecoveryScan, StorageError> {
    WalHeader::decode(bytes)?;
    let mut offset = WAL_HEADER_LEN;
    while offset < bytes.len() {
        let (_, consumed) = WalFrame::decode(&bytes[offset..], offset as u64)?;
        offset += consumed;
    }
    Ok(RecoveryScan {
        valid_prefix: offset as u64,
        action: RecoveryAction::Keep,
    })
}
