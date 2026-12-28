use crate::retention::RetentionError;
use blackbox_segment::footer::SegmentError;
use std::{fmt, io, path::PathBuf};

/// Expiration planning or deferred cleanup failed.
#[derive(Debug)]
pub enum ExpireError {
    Poisoned,
    InvalidSegment(SegmentError),
    Plan(RetentionError),
    Unlink {
        path: PathBuf,
        source: io::Error,
    },
    /// A retirement could not be made durable, so nothing was retired.
    Mark {
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for ExpireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Poisoned => f.write_str("engine lock poisoned"),
            Self::InvalidSegment(error) => write!(f, "invalid sealed segment: {error}"),
            Self::Plan(error) => write!(f, "retention plan failed: {error}"),
            Self::Unlink { path, source } => write!(f, "retire {}: {source}", path.display()),
            Self::Mark { path, source } => write!(f, "mark {}: {source}", path.display()),
        }
    }
}

impl std::error::Error for ExpireError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Poisoned => None,
            Self::InvalidSegment(error) => Some(error),
            Self::Plan(error) => Some(error),
            Self::Unlink { source, .. } | Self::Mark { source, .. } => Some(source),
        }
    }
}

pub(crate) fn expired_paths(
    snapshot: &crate::snapshot::Snapshot,
    policy: crate::retention::RetentionPolicy,
    watermark_ns: i64,
) -> Result<std::collections::HashSet<&std::path::Path>, ExpireError> {
    use crate::retention::{plan_retention, SealedSegment};
    use blackbox_segment::footer::SegmentHeader;

    let inventory = snapshot
        .sealed
        .iter()
        .filter_map(|segment| {
            let path = segment.path.as_deref()?;
            let header = SegmentHeader::parse(&segment.image);
            Some(header.map(|header| SealedSegment {
                path,
                max_t_ns: header.max_t_ns,
                size_bytes: segment.image.len() as u64,
            }))
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(ExpireError::InvalidSegment)?;
    let plan = plan_retention(&inventory, policy, watermark_ns).map_err(ExpireError::Plan)?;
    Ok(plan.evict.into_iter().map(|segment| segment.path).collect())
}

/// Durably mark every expired file before the new inventory is published.
///
/// After a failure the markers written here are removed again, as far as the
/// directory allows it.
pub(crate) fn mark_expired(
    snapshot: &crate::snapshot::Snapshot,
    paths: &std::collections::HashSet<&std::path::Path>,
) -> Result<(), ExpireError> {
    let mut written = Vec::new();
    for segment in snapshot.sealed.iter() {
        let Some(path) = segment.path.as_deref().filter(|path| paths.contains(path)) else {
            continue;
        };
        if let Err(source) = crate::retired::mark_all(path, &segment.image, &mut written) {
            for marked in &written {
                // The first error is the one to report.
                let _ = crate::retire::unlink_file(&crate::retired::marker_path(marked));
            }
            let path = path.to_path_buf();
            return Err(ExpireError::Mark { path, source });
        }
    }
    Ok(())
}
