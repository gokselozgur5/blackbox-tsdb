use crate::retention::RetentionError;
use blackbox_segment::footer::SegmentError;
use std::{fmt, io, path::PathBuf};

/// Expiration planning or deferred cleanup failed.
#[derive(Debug)]
pub enum ExpireError {
    Poisoned,
    InvalidSegment(SegmentError),
    Plan(RetentionError),
    Unlink { path: PathBuf, source: io::Error },
}

impl fmt::Display for ExpireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Poisoned => f.write_str("engine lock poisoned"),
            Self::InvalidSegment(error) => write!(f, "invalid sealed segment: {error}"),
            Self::Plan(error) => write!(f, "retention plan failed: {error}"),
            Self::Unlink { path, source } => write!(f, "retire {}: {source}", path.display()),
        }
    }
}

impl std::error::Error for ExpireError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Poisoned => None,
            Self::InvalidSegment(error) => Some(error),
            Self::Plan(error) => Some(error),
            Self::Unlink { source, .. } => Some(source),
        }
    }
}
