use std::{fs, io, io::Write, path::Path, path::PathBuf};

use blackbox_engine::retention::{plan_retention, RetentionPolicy, SealedSegment};
use blackbox_segment::footer::SegmentHeader;

/// Reads the path, latest timestamp and length of each `.seg` file, read-only.
fn inventory(dir: &Path) -> io::Result<Vec<(PathBuf, i64, u64)>> {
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
        // Reading a pipe would block, so only regular files are opened.
        if !fs::metadata(&path)?.is_file() {
            return Err(invalid("not a regular file".into()));
        }
        let image = fs::read(&path)?;
        let header = SegmentHeader::parse(&image).map_err(|error| invalid(error.to_string()))?;
        found.push((path, header.max_t_ns, image.len() as u64));
    }
    Ok(found)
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
