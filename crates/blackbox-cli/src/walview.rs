use std::io::{self, Write};

use blackbox_wal::{StorageError, WalHeader};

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

/// Reports header metadata from a WAL snapshot.
pub fn inspect_wal(bytes: &[u8], mut out: impl Write) -> Result<(), InspectError> {
    let header = WalHeader::decode(bytes).map_err(InspectError::InvalidWal)?;
    writeln!(
        out,
        "header flags={} created_ns={}",
        header.flags, header.created_ns
    )?;
    Ok(())
}
