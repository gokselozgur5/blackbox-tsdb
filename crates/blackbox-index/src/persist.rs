use crate::format::MAX_IMAGE_BYTES;
use crate::{FormatError, TagDictionary};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug)]
pub enum PersistenceError {
    Io(io::Error),
    Format(FormatError),
    SyncDirectoryAfterRename(io::Error),
}

impl TagDictionary {
    /// Loads an entire dictionary from a bounded file image.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, PersistenceError> {
        let mut image = Vec::new();
        File::open(path)
            .map_err(PersistenceError::Io)?
            .take(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_end(&mut image)
            .map_err(PersistenceError::Io)?;
        Self::decode(&image).map_err(PersistenceError::Format)
    }

    /// Publishes a complete image using an atomic replacement in the same directory.
    ///
    /// Use a private parent directory and reserve names starting with
    /// `.tag-dictionary-` for staging. Serialize saves to the same path if
    /// the order of publication matters.
    ///
    /// A directory sync error means replacement occurred but durability is uncertain.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), PersistenceError> {
        const MAX_STAGE_ATTEMPTS: usize = 128;
        static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

        let path = path.as_ref();
        let name = path
            .file_name()
            .ok_or_else(|| PersistenceError::Io(io::ErrorKind::InvalidInput.into()))?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let image = self.encode().map_err(PersistenceError::Format)?;
        let directory = File::open(parent).map_err(PersistenceError::Io)?;
        let mut stage = None;
        for _ in 0..MAX_STAGE_ATTEMPTS {
            let serial = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
            let Some(candidate) = staging_candidate(parent, name, std::process::id(), serial)
            else {
                continue;
            };
            match File::create_new(&candidate) {
                Ok(file) => {
                    stage = Some((candidate, file));
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(PersistenceError::Io(error)),
            }
        }
        let (staging, mut file) = stage.ok_or_else(|| {
            PersistenceError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not reserve a dictionary staging file",
            ))
        })?;
        let prepared = file.write_all(&image).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = prepared.and_then(|()| fs::rename(&staging, path)) {
            let _ = fs::remove_file(staging);
            return Err(PersistenceError::Io(error));
        }
        directory
            .sync_all()
            .map_err(PersistenceError::SyncDirectoryAfterRename)
    }
}

fn staging_candidate(parent: &Path, name: &OsStr, pid: u32, serial: u64) -> Option<PathBuf> {
    let basename = format!(".tag-dictionary-{pid}-{serial}.tmp");
    (!name.eq_ignore_ascii_case(OsStr::new(&basename))).then(|| parent.join(basename))
}

impl std::fmt::Display for PersistenceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "dictionary I/O failed: {error}"),
            Self::Format(error) => std::fmt::Display::fmt(error, formatter),
            Self::SyncDirectoryAfterRename(error) => {
                write!(
                    formatter,
                    "dictionary was replaced but directory sync failed: {error}"
                )
            }
        }
    }
}

impl std::error::Error for PersistenceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) | Self::SyncDirectoryAfterRename(error) => Some(error),
            Self::Format(error) => Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::staging_candidate;
    use std::ffi::OsStr;
    use std::path::Path;

    #[test]
    fn staging_candidate_skips_ascii_case_variants_of_destination() {
        let parent = Path::new(".");
        for name in [
            ".tag-dictionary-42-0.tmp",
            ".TAG-DICTIONARY-42-0.TMP",
            ".Tag-Dictionary-42-0.TmP",
        ] {
            assert!(staging_candidate(parent, OsStr::new(name), 42, 0).is_none());
            assert!(staging_candidate(parent, OsStr::new(name), 42, 1).is_some());
        }
    }
}
