//! Reading a sample log that carries seal marks.

use crate::head::RestoreError;
use blackbox_wal::{decode_record, MarkKind, Sample, SeriesId, WalRecord, WAL_HEADER_LEN};

/// The seal marks of a log do not allow it to be restored.
#[derive(Debug, PartialEq, Eq)]
pub enum CheckpointError {
    /// The mark at `offset` does not close an open seal of the same image.
    UnmatchedMark { offset: u64 },
}

/// Returns the samples to replay from a log whose header has been checked:
/// those that no committed seal covers.
pub(crate) fn scan(wal: &[u8]) -> Result<Vec<(SeriesId, Sample)>, RestoreError> {
    let mut unsealed = Vec::new();
    // The last unresolved begin mark and the number of samples before it.
    let mut open = None;
    let mut offset = WAL_HEADER_LEN;
    while offset < wal.len() {
        let (record, consumed) =
            decode_record(&wal[offset..], offset as u64).map_err(RestoreError::Wal)?;
        match record {
            WalRecord::Sample(series, sample) => unsealed.push((series, sample)),
            WalRecord::Mark(mark) if mark.kind() == MarkKind::Begin => {
                open = Some((mark, unsealed.len()));
            }
            WalRecord::Mark(mark) => {
                let unmatched = CheckpointError::UnmatchedMark {
                    offset: offset as u64,
                };
                let (_, cut) = open
                    .take()
                    .filter(|(begin, _)| mark == begin.committed() || mark == begin.aborted())
                    .ok_or(RestoreError::Checkpoint(unmatched))?;
                if mark.kind() == MarkKind::Committed {
                    unsealed.drain(..cut);
                }
            }
        }
        offset += consumed;
    }
    Ok(unsealed)
}
