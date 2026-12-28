use std::{collections::HashMap, fs, io, io::Write, path::Path, path::PathBuf};

use blackbox_engine::replaces::{self, Replaced};
use blackbox_engine::retention::{plan_retention, RetentionPolicy, SealedSegment};
use blackbox_engine::retired;
use blackbox_segment::footer::SegmentHeader;

use crate::range::{holds_all, is_gone, list_once, read_segment, Identity, RangeError};

/// Path, latest timestamp and length of one segment, then its own image as a
/// list names it and the images that it stands for.
type Entry = (PathBuf, i64, u64, Replaced, Vec<Replaced>);

/// What was read from each file, by path. It is kept from round to round.
type Kept = HashMap<PathBuf, (Identity, i64, u64, Replaced, Vec<Replaced>)>;

/// Reads each `.seg` file, read-only.
///
/// A second listing shows whether the files that were read are still in place.
/// A segment that was merged under a new name is only in that listing.
/// A round that starts over does not open an unchanged file again.
/// If files were only removed, the round ends and reports the ones still there.
/// A third listing shows whether the shorter one missed a merged segment.
/// Removals that are faster than one listing still delay the preview.
///
/// A file that the list of a found output names is left out, as in `range`.
fn inventory(dir: &Path) -> io::Result<Vec<Entry>> {
    let mut found = settle(|| list(dir))?;
    let lists = found.iter().flat_map(|(.., list)| list);
    let replaced: Vec<_> = lists.cloned().collect();
    found.retain(|(_, _, _, own, _)| !replaced.contains(own));
    Ok(found)
}

/// The rounds of `inventory`, with the listing passed in.
fn settle(mut list: impl FnMut() -> io::Result<Vec<Listed>>) -> io::Result<Vec<Entry>> {
    let mut kept = Kept::new();
    loop {
        let first = list()?;
        let Some(mut found) = scan(&first, &mut kept)? else {
            continue;
        };
        let second = list()?;
        let Some(left) = added(&first, &second) else {
            // Files were only removed. A segment that was merged while the second
            // listing was taken can be missing in it, but is in the next one.
            if holds_all(&second, &first) && holds_all(&list()?, &second) {
                let place = |path: &PathBuf| second.binary_search_by(|(name, _)| name.cmp(path));
                found.retain(|(path, ..)| place(path).is_ok());
                return Ok(found);
            }
            continue;
        };
        if let Some(more) = scan(left, &mut kept)? {
            found.extend(more);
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

/// Reads the listed segments, or returns `None` if one of them changed.
///
/// A file whose path and identity are in `kept` is not opened.
fn scan<'a>(
    listed: impl IntoIterator<Item = &'a Listed>,
    kept: &mut Kept,
) -> io::Result<Option<Vec<Entry>>> {
    let mut found = Vec::new();
    for (name, identity) in listed {
        let path = name.clone();
        if let Some((known, max_t_ns, size, own, list)) = kept.get(&path) {
            if known == identity {
                found.push((path, *max_t_ns, *size, own.clone(), list.clone()));
                continue;
            }
        }
        let invalid = |reason: String| {
            let message = format!("{}: {reason}", path.display());
            io::Error::new(io::ErrorKind::InvalidData, message)
        };
        // Reading a pipe would block, so only regular files are opened.
        let image = match fs::metadata(&path) {
            Ok(metadata) if !metadata.is_file() => {
                return Err(invalid("not a regular file".into()));
            }
            Ok(_) => read_segment(&path),
            Err(error) => Err(error),
        };
        let (image, opened) = match image {
            Ok((image, opened)) if opened == *identity => (image, opened),
            // Another file has the name now, so the listing is out of date.
            Ok(_) => return Ok(None),
            Err(error) if is_gone(&path, &error) => return Ok(None),
            Err(error) => return Err(named(&path, error)),
        };
        // A retired file is no part of the inventory that retention looks at.
        if retired::is_retired(&path, &image).map_err(|error| named(&path, error))? {
            continue;
        }
        let header = SegmentHeader::parse(&image).map_err(|error| invalid(error.to_string()))?;
        let size = image.len() as u64;
        // A damaged list is an error that names the segment.
        let list = replaces::read(&path, &image)?;
        let own = Replaced::new(&path, &image);
        let entry = (opened, header.max_t_ns, size, own.clone(), list.clone());
        kept.insert(path.clone(), entry);
        found.push((path, header.max_t_ns, size, own, list));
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
        .map(|(path, max_t_ns, size_bytes, ..)| SealedSegment {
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

/// Entries of `second` still to read, or `None` to start over.
fn added<'a>(first: &[Listed], second: &'a [Listed]) -> Option<Vec<&'a Listed>> {
    let new = |(path, _): &&Listed| first.binary_search_by(|(name, _)| name.cmp(path)).is_err();
    holds_all(first, second).then(|| second.iter().filter(new).collect())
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

    /// The header is all the preview reads: magic, version, two times, count, CRC.
    fn header(t_ns: i64) -> Vec<u8> {
        let mut image = b"BSEG\x01\x00\x00\x00".to_vec();
        image.extend([t_ns.to_le_bytes(), t_ns.to_le_bytes()].concat());
        image.extend(0u32.to_le_bytes());
        image.extend(blackbox_wal::crc32c(&image).to_le_bytes());
        image
    }

    #[test]
    fn a_kept_segment_is_read_again_if_another_file_has_its_name() {
        let dir = std::env::temp_dir().join(format!("plan-reused-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (staged, path) = (dir.join("a.tmp"), dir.join("a.seg"));
        let mut kept = Kept::new();
        let latest = [1, 9].map(|t_ns| {
            // The second file has the same name and length, but is another file.
            fs::write(&staged, header(t_ns)).unwrap();
            fs::rename(&staged, &path).unwrap();
            let found = scan(&list(&dir).unwrap(), &mut kept).unwrap().unwrap();
            found[0].1
        });
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(latest, [1, 9]);
    }

    #[cfg(unix)]
    #[test]
    fn a_kept_segment_is_not_opened_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("plan-kept-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.seg");
        fs::write(&path, header(1)).unwrap();
        let listed = list(&dir).unwrap();
        let mut kept = Kept::new();
        let first = scan(&listed, &mut kept).unwrap();
        // Opening the file again would now fail, unless the test runs as root.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        let second = scan(&listed, &mut kept).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(first.is_some());
        assert_eq!(second, first);
    }

    #[test]
    fn a_shorter_listing_stands_only_if_the_next_one_has_no_new_name() {
        let dir = std::env::temp_dir().join(format!("plan-settle-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // The names in each listing. The last listing is repeated.
        let reported = |listings: &[&[&str]]| -> Vec<String> {
            for name in ["a", "b", "c"] {
                fs::write(dir.join(name), header(1)).unwrap();
            }
            let mut rounds = listings.iter();
            let mut names = rounds.next().unwrap();
            let found = settle(|| {
                let entry = |name: &&str| {
                    let path = dir.join(name);
                    let identity = Identity::of(&fs::metadata(&path).unwrap());
                    (path, identity)
                };
                let listed = names.iter().map(entry).collect();
                names = rounds.next().unwrap_or(names);
                Ok(listed)
            });
            let name = |(path, ..): Entry| path.file_name().unwrap().to_str().unwrap().into();
            found.unwrap().into_iter().map(name).collect()
        };
        let removed = reported(&[&["a", "b"], &["b"]]);
        // Starting over would report the third listing.
        let ended = reported(&[&["a", "b"], &["b"], &[]]);
        // `a` was merged into `c`, which the second listing missed.
        let merged = reported(&[&["a", "b"], &["b"], &["b", "c"]]);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(removed, ["b"]);
        assert_eq!(ended, ["b"]);
        assert_eq!(merged, ["b", "c"]);
    }
}
