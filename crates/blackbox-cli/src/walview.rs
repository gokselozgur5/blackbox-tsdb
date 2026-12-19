use std::io::{self, Write};

use blackbox_wal::{
    scan_recovery, RecoveryAction, StorageError, WalFrame, WalHeader, WAL_HEADER_LEN,
};

/// A failure to write the report or validate the WAL.
#[derive(Debug)]
pub enum InspectError {
    Output(io::Error),
    InvalidWal(StorageError),
}

impl From<io::Error> for InspectError {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}

/// Reports header metadata, verified records, and tail status from a WAL snapshot.
///
/// An incomplete or corrupt WAL returns an error after reporting the verified prefix.
pub fn inspect_wal(bytes: &[u8], mut out: impl Write) -> Result<(), InspectError> {
    let header = match WalHeader::decode(bytes) {
        Ok(header) => header,
        Err(error) => {
            writeln!(out, "tail=invalid-header offset=0")?;
            return Err(InspectError::InvalidWal(error));
        }
    };
    writeln!(
        out,
        "header flags={} created_ns={}",
        header.flags, header.created_ns
    )?;
    let mut offset = WAL_HEADER_LEN;
    while offset < bytes.len() {
        let (frame, len) = match WalFrame::decode(&bytes[offset..], offset as u64) {
            Ok(decoded) => decoded,
            Err(error) => {
                let tail = match scan_recovery(bytes).map(|scan| scan.action) {
                    Ok(RecoveryAction::TruncateIncompleteFrame) => "incomplete-frame",
                    Ok(RecoveryAction::TruncateChecksumMismatch) => "checksum-mismatch",
                    _ => "corrupt",
                };
                writeln!(out, "tail={tail} offset={offset}")?;
                return Err(InspectError::InvalidWal(error));
            }
        };
        writeln!(
            out,
            "record offset={offset} series={} t_ns={} frame_bytes={len}",
            frame.series.0, frame.t_ns
        )?;
        offset += len;
    }
    writeln!(out, "tail=clean offset={offset}")?;
    Ok(())
}
