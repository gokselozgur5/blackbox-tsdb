use std::{fs, io, io::Write, path::Path, path::PathBuf};

use blackbox_engine::retention::{plan_retention, RetentionPolicy, SealedSegment};
use blackbox_segment::footer::SegmentHeader;

use crate::range::{is_gone, list_once, read_segment, Identity, RangeError};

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

/// Puts the path of the segment in front of an error.
fn named(path: &Path, error: io::Error) -> io::Error {
    let message = format!("{}: {error}", path.display());
    io::Error::new(error.kind(), message)
}

/// `list_once` with the path of the segment that failed in the error.
fn list(dir: &Path) -> io::Result<Vec<Listed>> {
    loop {
        let error = match list_once(dir) {
            Ok(listed) => return Ok(listed),
            Err(RangeError::Io(error)) => error,
            Err(error) => return Err(io::Error::other(error.to_string())),
        };
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            match fs::metadata(&path) {
                _ if path.extension().is_none_or(|extension| extension != "seg") => {}
                Err(failed) if !is_gone(&path, &failed) => return Err(named(&path, failed)),
                _ => {}
            }
        }
        // A name that was missing for a moment is listed again.
        if error.kind() != io::ErrorKind::NotFound {
            return Err(error);
        }
    }
}

/// Lists `dir` once, or returns `None` if a listed segment disappeared.
fn scan(dir: &Path) -> io::Result<Option<Vec<Entry>>> {
    let mut found = Vec::new();
    for (path, identity) in list(dir)? {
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
        // Reading a pipe would block, so only regular files are opened.
        let image = match fs::metadata(&path) {
            Ok(metadata) if !metadata.is_file() => {
                return Err(invalid("not a regular file".into()));
            }
            Ok(_) => read_segment(&path),
            Err(error) => Err(error),
        };
        let image = match image {
            Ok((image, opened)) if opened == identity => image,
            // Another file has the name now, so the listing is out of date.
            Ok(_) => return Ok(None),
            Err(error) if vanished(&error) => return Ok(None),
            Err(error) => return Err(named(&path, error)),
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

type Listed = (PathBuf, Identity);

#[cfg(test)]
fn added<'a>(first: &[Listed], second: &'a [Listed]) -> Option<Vec<&'a Listed>> {
    let has = |list: &[Listed], path| list.iter().any(|(name, _)| name == path);
    let kept = first.iter().all(|(path, _)| has(second, path));
    kept.then(|| {
        second
            .iter()
            .filter(|(path, _)| !has(first, path))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_listing_decides_what_is_left_to_read() {
        let dir = std::env::temp_dir().join(format!("plan-added-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let listing = |entries: &[(&str, &str)]| -> Vec<Listed> {
            let entry = |&(name, file): &(&str, &str)| {
                fs::File::create_new(dir.join(file)).ok();
                let metadata = fs::metadata(dir.join(file)).unwrap();
                (name.into(), Identity::of(&metadata))
            };
            entries.iter().map(entry).collect()
        };
        let first = listing(&[("a", "a"), ("b", "b")]);
        let rows = [
            listing(&[("a", "a"), ("b", "b")]),
            listing(&[("a", "a"), ("b", "b"), ("c", "c")]),
            listing(&[("a", "a"), ("b", "other"), ("c", "b")]),
            listing(&[("c", "c")]),
        ];
        let read = rows.each_ref().map(|second| {
            added(&first, second).map(|left| left.iter().map(|(path, _)| path.clone()).collect())
        });
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(read, [Some(vec![]), Some(vec!["c".into()]), None, None]);
    }
}
