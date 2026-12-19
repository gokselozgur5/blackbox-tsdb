use std::{fmt, io};

use crate::{SeriesId, StorageError};

/// A failure to recover or update a series catalog.
#[derive(Debug, PartialEq, Eq)]
pub enum CatalogError {
    Io(io::ErrorKind),
    InvalidHeader,
    UnsupportedVersion(u16),
    Frame(StorageError),
    InvalidKey { offset: u64 },
    Conflict { offset: u64, id: SeriesId },
    Exhausted,
    Poisoned,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => write!(f, "catalog I/O failed: {kind}"),
            Self::InvalidHeader => f.write_str("invalid or incomplete catalog header"),
            Self::UnsupportedVersion(version) => write!(f, "unsupported catalog version {version}"),
            Self::Frame(error) => write!(f, "invalid catalog frame: {error:?}"),
            Self::InvalidKey { offset } => write!(f, "invalid channel key at byte {offset}"),
            Self::Conflict { offset, id } => {
                write!(
                    f,
                    "conflicting catalog registration for ID {} at byte {offset}",
                    id.0
                )
            }
            Self::Exhausted => f.write_str("series identifiers exhausted"),
            Self::Poisoned => f.write_str("catalog must be reopened after an uncertain write"),
        }
    }
}

impl std::error::Error for CatalogError {}

impl From<io::Error> for CatalogError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

fn persist(backend: &mut (impl crate::AppendIo + ?Sized), mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        match backend.write_at_end(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => {
                bytes = bytes.get(written..).ok_or(io::ErrorKind::InvalidData)?;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    backend.sync()
}
