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

/// An exclusive session for a dedicated series catalog.
pub struct SeriesCatalog<'a, B: ?Sized> {
    backend: &'a mut B,
    registry: crate::SeriesRegistry,
    end: u64,
    poisoned: bool,
}

impl<'a, B: crate::AppendIo + ?Sized> SeriesCatalog<'a, B> {
    /// Opens and validates a catalog, initializing an empty file.
    ///
    /// Use a separate file from the sample WAL. The backend must hold exclusive
    /// access, and the caller must ensure the file's directory entry is durable.
    /// Damaged catalogs are rejected without repair.
    pub fn open(backend: &'a mut B) -> Result<Self, CatalogError> {
        use crate::catalog_record::{replay, HEADER};

        let bytes = backend.read_snapshot()?;
        let (registry, end) = if bytes.is_empty() {
            persist(backend, HEADER)?;
            (crate::SeriesRegistry::default(), HEADER.len())
        } else {
            let registry = replay(&bytes)?;
            // A complete record may have survived a failed sync.
            backend.sync()?;
            (registry, bytes.len())
        };
        Ok(Self {
            backend,
            registry,
            end: end as u64,
            poisoned: false,
        })
    }

    /// Looks up a registration already made durable.
    pub fn get(&self, key: &crate::ChannelKey) -> Option<SeriesId> {
        self.registry.get(key)
    }

    /// Iterates durable registrations in ascending identifier order.
    ///
    /// Keys expose their names and canonical tag strings. The iterator borrows
    /// the catalog and sorts the mappings without accessing the backend.
    pub fn iter(&self) -> impl Iterator<Item = (SeriesId, &crate::ChannelKey)> {
        self.registry.entries_by_id()
    }

    /// Reports whether the key fits in a catalog record, without writing it.
    ///
    /// Returns the frame error that `register` would report for the size of a
    /// new record. The catalog is left unchanged. Identifier exhaustion and a
    /// poisoned session are not reported.
    pub fn check(&self, key: &crate::ChannelKey) -> Result<(), CatalogError> {
        crate::catalog_record::encode(SeriesId(0), key, self.end).map(drop)
    }

    /// Registers a key and returns its ID after the new record has synced.
    ///
    /// A failed write or sync blocks further registration until reopen. A
    /// complete record may be recovered even when its registration returned
    /// an error. Previously committed mappings remain available through lookup.
    pub fn register(&mut self, key: crate::ChannelKey) -> Result<SeriesId, CatalogError> {
        if self.poisoned {
            return Err(CatalogError::Poisoned);
        }
        if let Some(id) = self.get(&key) {
            return Ok(id);
        }
        let id = self
            .registry
            .next_id()
            .map_err(|_| CatalogError::Exhausted)?;
        let bytes = crate::catalog_record::encode(id, &key, self.end)?;
        let end = self
            .end
            .checked_add(bytes.len() as u64)
            .ok_or(CatalogError::Frame(StorageError::BoundsViolation {
                offset: self.end,
                len: bytes.len(),
            }))?;

        if let Err(error) = persist(self.backend, &bytes) {
            self.poisoned = true;
            return Err(error.into());
        }
        self.end = end;
        self.registry
            .register(key)
            .map_err(|_| CatalogError::Exhausted)
    }
}
