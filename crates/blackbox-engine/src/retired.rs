//! The `<segment>.retired` file: retention removed this image from the inventory.

use crate::replaces::is_absent;
use blackbox_wal::crc32c;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 4] = b"BRT1";

/// The name of the marker that belongs to `segment`.
pub fn marker_path(segment: &Path) -> PathBuf {
    let mut name = segment.as_os_str().to_owned();
    name.push(".retired");
    name.into()
}

// magic, image length and crc, then the crc of all bytes before it.
// Integers are little-endian.
fn encode(image: &[u8]) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend((image.len() as u64).to_le_bytes());
    bytes.extend(crc32c(image).to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    bytes
}

/// Returns true if retention retired `image`, held by `segment`.
///
/// A marker that was written for another image of the same name says nothing.
pub fn is_retired(segment: &Path, image: &[u8]) -> io::Result<bool> {
    let marker = marker_path(segment);
    let bytes = match fs::read(&marker) {
        Ok(bytes) => bytes,
        Err(error) if is_absent(&marker, &error) => return Ok(false),
        Err(error) => {
            let message = format!("{}: {error}", marker.display());
            return Err(io::Error::new(error.kind(), message));
        }
    };
    let sound = bytes.len() == 20
        && bytes.starts_with(MAGIC)
        && bytes[16..] == crc32c(&bytes[..16]).to_le_bytes();
    if !sound {
        let message = format!("{}: damaged retired marker", segment.display());
        return Err(io::Error::new(io::ErrorKind::InvalidData, message));
    }
    Ok(bytes == encode(image))
}

/// Durably record that `image`, held by `segment`, left the inventory.
pub(crate) fn mark(segment: &Path, image: &[u8]) -> io::Result<()> {
    crate::retire::write_durably(&marker_path(segment), &encode(image))
}

/// Mark `segment` and every file still holding an image that it stands for,
/// and add each marked path to `written`.
pub(crate) fn mark_all(segment: &Path, image: &[u8], written: &mut Vec<PathBuf>) -> io::Result<()> {
    let directory = segment.parent().ok_or(io::ErrorKind::InvalidInput)?;
    // The segment goes last: after a stop in between it still stands for the
    // files that have no marker yet.
    let mut files = Vec::new();
    for replaced in crate::replaces::read(segment, image)? {
        files.extend(replaced.locate(directory)?);
    }
    files.push((segment.to_path_buf(), image.to_vec()));
    for (path, image) in files {
        if !is_retired(&path, &image)? {
            written.push(path.clone());
            mark(&path, &image)?;
        }
    }
    Ok(())
}

/// Remove the marker of `segment`, but only once the segment itself is gone.
pub(crate) fn remove_orphan(segment: &Path) -> io::Result<()> {
    let marker = marker_path(segment);
    match fs::symlink_metadata(&marker) {
        Ok(_) => {}
        Err(error) if is_absent(&marker, &error) => return Ok(()),
        Err(error) => return Err(error),
    }
    match fs::symlink_metadata(segment) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            crate::retire::unlink_file(&marker)
        }
        Ok(_) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Prepare `destination` for a publication of `image`.
///
/// Returns false if the file is there and marked as retired for this image. A
/// marker whose file is gone is removed, so that it cannot hide the new file.
pub(crate) fn claim(destination: &Path, image: &[u8]) -> io::Result<bool> {
    remove_orphan(destination)?;
    let marked = fs::symlink_metadata(destination).is_ok() && is_retired(destination, image)?;
    Ok(!marked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bbx-retired-{tag}-{}", std::process::id()));
        fs::create_dir(&dir).expect("create test dir");
        dir
    }

    #[cfg(unix)]
    #[test]
    fn a_marker_behind_a_too_long_path_is_not_absent() {
        let dir = test_dir("path");
        mark(&dir.join("a.seg"), b"x").expect("write marker");
        // The same file through a path of more than 4096 bytes.
        let retired = is_retired(&dir.join("./".repeat(2500)).join("a.seg"), b"x");
        fs::remove_dir_all(&dir).expect("remove test dir");
        let error = retired.expect_err("the marker exists");
        assert_eq!(error.kind(), io::ErrorKind::InvalidFilename);
    }

    #[test]
    fn long_segment_name_has_no_marker() {
        let dir = test_dir("long");
        let segment = dir.join(format!("{}.seg", "a".repeat(246)));
        let retired = is_retired(&segment, b"x");
        let removed = remove_orphan(&segment);
        fs::remove_dir(&dir).expect("remove test dir");
        assert!(!retired.expect("is retired"));
        removed.expect("remove orphan");
    }

    #[test]
    fn an_unreadable_marker_is_named() {
        let dir = test_dir("named");
        let segment = dir.join("a.seg");
        let marker = marker_path(&segment);
        fs::create_dir(&marker).expect("create directory at the marker path");
        let retired = is_retired(&segment, b"x");
        fs::remove_dir_all(&dir).expect("remove test dir");
        let text = retired.expect_err("unreadable marker").to_string();
        assert!(text.starts_with(&marker.display().to_string()), "{text}");
    }
}
