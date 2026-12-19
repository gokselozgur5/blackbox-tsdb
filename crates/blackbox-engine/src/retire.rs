use crate::{expire::ExpireError, snapshot::PublishedSegment};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

pub(crate) struct RetiredSegment {
    path: PathBuf,
    generation: Weak<PublishedSegment>,
}

impl RetiredSegment {
    pub(crate) fn new(path: PathBuf, generation: &Arc<PublishedSegment>) -> Self {
        Self {
            path,
            generation: Arc::downgrade(generation),
        }
    }

    pub(crate) fn reserves(&self, path: &Path) -> bool {
        self.path == path
    }
}

pub(crate) fn retry(
    pending: &mut Vec<RetiredSegment>,
    mut unlink: impl FnMut(&Path) -> io::Result<()>,
) -> Result<(), ExpireError> {
    let mut failure = None;
    pending.retain(|segment| {
        if segment.generation.upgrade().is_some() {
            return true;
        }
        match unlink(&segment.path) {
            Ok(()) => false,
            Err(source) => {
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

pub(crate) fn unlink_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::File::open(parent)?.sync_all()
}

impl RetiredSegment {
    pub(crate) fn reserves_alias(&self, path: &Path) -> bool {
        same_destination(&self.path, path)
    }
}

pub(crate) fn same_destination(left: &Path, right: &Path) -> bool {
    left == right
        || (left.parent() == right.parent()
            && left
                .file_name()
                .zip(right.file_name())
                .is_some_and(|(a, b)| {
                    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
                }))
}
