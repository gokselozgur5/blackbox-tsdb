use std::{fs, io, io::Write, path::Path, path::PathBuf};

use blackbox_engine::retention::{plan_retention, RetentionPolicy, SealedSegment};
use blackbox_segment::footer::SegmentHeader;

use crate::range::is_gone;

/// Path, latest timestamp and length of one segment.
type Entry = (PathBuf, i64, u64);

/// Reads each `.seg` file, read-only, until one listing loses no segment.
fn inventory(dir: &Path) -> io::Result<Vec<Entry>> {
    loop {
        if let Some(found) = scan(dir)? {
            return Ok(found);
        }
    }
}

/// Lists `dir` once, or returns `None` if a listed segment disappeared.
fn scan(dir: &Path) -> io::Result<Option<Vec<Entry>>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|extension| extension != "seg") {
            continue;
        }
        let invalid = |reason: String| {
            let message = format!("{}: {reason}", path.display());
            io::Error::new(io::ErrorKind::InvalidData, message)
        };
        // A writer may put the name back before `is_gone` looks, so any entry
        // that is not a link also counts as a segment that disappeared.
        let vanished = |error: &io::Error| {
            is_gone(&path, error)
                || error.kind() == io::ErrorKind::NotFound
                    && fs::symlink_metadata(&path).is_ok_and(|now| !now.is_symlink())
        };
        let named = |error: io::Error| {
            let message = format!("{}: {error}", path.display());
            io::Error::new(error.kind(), message)
        };
        // Reading a pipe would block, so only regular files are opened.
        let image = match fs::metadata(&path) {
            Ok(metadata) if !metadata.is_file() => {
                return Err(invalid("not a regular file".into()));
            }
            Ok(_) => fs::read(&path),
            Err(error) => Err(error),
        };
        let image = match image {
            Ok(image) => image,
            Err(error) if vanished(&error) => return Ok(None),
            Err(error) => return Err(named(error)),
        };
        let header = SegmentHeader::parse(&image).map_err(|error| invalid(error.to_string()))?;
        found.push((path, header.max_t_ns, image.len() as u64));
    }
    Ok(Some(found))
}

/// Report what retention under `policy` at `now_ns` would remove from `dir`.
///
/// Each selected segment is one `segment path=.. reason=age|size bytes=..` line,
/// oldest first, followed by `total retained_bytes=..`. No file is changed.
pub fn preview_retention(
    dir: &Path,
    policy: RetentionPolicy,
    now_ns: i64,
    mut out: impl Write,
) -> io::Result<()> {
    let found = inventory(dir)?;
    let segments: Vec<_> = found
        .iter()
        .map(|(path, max_t_ns, size_bytes)| SealedSegment {
            path,
            max_t_ns: *max_t_ns,
            size_bytes: *size_bytes,
        })
        .collect();
    let age_only = RetentionPolicy {
        max_bytes: None,
        ..policy
    };
    // The age limit alone tells which of the selected segments have expired.
    let expired = plan_retention(&segments, age_only, now_ns).map_err(io::Error::other)?;
    let plan = plan_retention(&segments, policy, now_ns).map_err(io::Error::other)?;
    for segment in &plan.evict {
        let reason = if expired.evict.contains(segment) {
            "age"
        } else {
            "size"
        };
        let (path, bytes) = (segment.path.display(), segment.size_bytes);
        writeln!(out, "segment path={path} reason={reason} bytes={bytes}")?;
    }
    writeln!(out, "total retained_bytes={}", plan.retained_bytes)?;
    out.flush()
}
