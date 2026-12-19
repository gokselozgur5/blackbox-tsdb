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
