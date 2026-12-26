//! Reading a sample log that carries seal marks.

use crate::head::RestoreError;
use blackbox_wal::{decode_record, Sample, SeriesId, WalRecord, WAL_HEADER_LEN};

/// Returns the samples to replay from a log whose header has been checked.
pub(crate) fn scan(wal: &[u8]) -> Result<Vec<(SeriesId, Sample)>, RestoreError> {
    let mut unsealed = Vec::new();
    let mut offset = WAL_HEADER_LEN;
    while offset < wal.len() {
        let (record, consumed) =
            decode_record(&wal[offset..], offset as u64).map_err(RestoreError::Wal)?;
        if let WalRecord::Sample(series, sample) = record {
            unsealed.push((series, sample));
        }
        offset += consumed;
    }
    Ok(unsealed)
}
