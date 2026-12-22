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
            write_tail(&mut out, false, "invalid-header", 0)?;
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
                write_tail(&mut out, false, tail, offset)?;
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
    write_tail(&mut out, false, "clean", offset)?;
    Ok(())
}

fn write_tail(out: &mut impl Write, json: bool, status: &str, offset: usize) -> io::Result<()> {
    if json {
        writeln!(
            out,
            r#"{{"type":"tail","status":"{status}","offset":{offset}}}"#
        )
    } else {
        writeln!(out, "tail={status} offset={offset}")
    }
}
