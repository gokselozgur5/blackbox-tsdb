use crate::{expire::ExpireError, snapshot::PublishedSegment};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

pub(crate) struct RetiredSegment {
    path: PathBuf,
    /// Image length, kept because the image is freed with its last snapshot.
    size_bytes: u64,
    generation: Weak<PublishedSegment>,
    /// The file is gone, but its directory may not be synced yet.
    unlinked: bool,
}

impl RetiredSegment {
    pub(crate) fn new(path: PathBuf, generation: &Arc<PublishedSegment>) -> Self {
        Self {
            path,
            size_bytes: generation.image.len() as u64,
            generation: Arc::downgrade(generation),
            unlinked: false,
        }
    }

    /// A file that was retired before a restart, so that no snapshot holds it.
    pub(crate) fn released(path: PathBuf, size_bytes: u64) -> Self {
        Self {
            path,
            size_bytes,
            generation: Weak::new(),
            unlinked: false,
        }
    }
}

/// Remove the files whose last snapshot is released.
///
/// `unlink` is not called again for a file that it already removed, because
/// the name may belong to a new file by then; only the directory is synced.
pub(crate) fn retry(
    pending: &mut Vec<RetiredSegment>,
    mut unlink: impl FnMut(&Path) -> io::Result<()>,
) -> Result<(), ExpireError> {
    let mut failure = None;
    pending.retain_mut(|segment| {
        if segment.generation.upgrade().is_some() {
            return true;
        }
        let result = if segment.unlinked {
            sync_parent(&segment.path)
        } else {
            unlink(&segment.path)
        };
        // The list and the marker go only after the file itself.
        let result = result
            .and_then(|()| crate::replaces::remove_orphan(&segment.path))
            .and_then(|()| crate::retired::remove_orphan(&segment.path));
        match result {
            Ok(()) => false,
            Err(source) => {
                segment.unlinked |= std::fs::symlink_metadata(&segment.path)
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
                failure.get_or_insert_with(|| ExpireError::Unlink {
                    path: segment.path.clone(),
                    source,
                });
                true
            }
        }
    });
    failure.map_or(Ok(()), Err)
}

/// Replace `destination` with `bytes` through a synced `.tmp` file.
pub(crate) fn write_durably(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut staging = destination.as_os_str().to_owned();
    staging.push(".tmp");
    unlink_file(Path::new(&staging))?;
    let mut file = std::fs::File::create_new(&staging)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&staging, destination)?;
    sync_parent(destination)
}

pub(crate) fn unlink_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    sync_parent(path)
}

fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::File::open(parent)?.sync_all()
}

impl RetiredSegment {
    pub(crate) fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    /// Whether a snapshot still holds the retired generation.
    pub(crate) fn is_pinned(&self) -> bool {
        self.generation.upgrade().is_some()
    }

    pub(crate) fn is_unlinked(&self) -> bool {
        self.unlinked
    }

    pub(crate) fn reserves_alias(&self, path: &Path) -> bool {
        same_destination(&self.path, path) || same_file(&self.path, path)
    }
}

pub(crate) fn same_destination(left: &Path, right: &Path) -> bool {
    left == right
        || (left.parent() == right.parent()
            && left
                .file_name()
                .zip(right.file_name())
                .is_some_and(|(a, b)| match (a.to_str(), b.to_str()) {
                    (Some(a), Some(b)) => a.to_lowercase() == b.to_lowercase(),
                    _ => a.eq_ignore_ascii_case(b),
                }))
}

/// Whether both paths exist and are one file, however each name is spelled.
#[cfg(unix)]
pub(crate) fn same_file(left: &Path, right: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let identity = |path| std::fs::symlink_metadata(path).map(|file| (file.dev(), file.ino()));
    matches!((identity(left), identity(right)), (Ok(a), Ok(b)) if a == b)
}

/// File identity is not read on this platform; names are compared alone.
#[cfg(not(unix))]
pub(crate) fn same_file(_left: &Path, _right: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn same_destination_keeps_distinct_non_utf8_names_apart() {
        use super::same_destination;
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

        let cases: [(&[u8], &[u8], bool); 4] = [
            (b"\xff.seg", b"\xfe.seg", false),
            (b"\xffA.seg", b"\xffa.seg", true),
            (b"g1.seg", b"G1.seg", true),
            (b"g1.seg", b"g2.seg", false),
        ];
        for (left, right, expected) in cases {
            let same = same_destination(
                Path::new(OsStr::from_bytes(left)),
                Path::new(OsStr::from_bytes(right)),
            );
            assert_eq!(same, expected, "{left:?} against {right:?}");
        }
    }
}
