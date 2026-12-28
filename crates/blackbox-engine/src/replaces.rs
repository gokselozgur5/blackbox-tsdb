//! The `<output>.replaces` file: the images that a compaction output stands for.
//!
//! A compaction output name may be at most 242 bytes, so that the name of its
//! staging list (name + `.replaces.tmp`) stays within 255 bytes.

use blackbox_wal::crc32c;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 4] = b"BRP1";

/// One replaced image, known by its file name, length and checksum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replaced {
    name: Vec<u8>,
    len: u64,
    crc: u32,
}

impl Replaced {
    /// Describe `image` under the file name of `path`.
    pub fn new(path: &Path, image: &[u8]) -> Self {
        let name = path.file_name().unwrap_or_default();
        Self {
            name: name.as_encoded_bytes().to_vec(),
            len: image.len() as u64,
            crc: crc32c(image),
        }
    }

    /// The file in `directory` that still holds this image, with its bytes.
    pub(crate) fn locate(&self, directory: &Path) -> io::Result<Option<(PathBuf, Vec<u8>)>> {
        #[cfg(unix)]
        let name = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&self.name);
        #[cfg(not(unix))]
        let name = String::from_utf8_lossy(&self.name).into_owned();
        let path = directory.join(name);
        match fs::read(&path) {
            Ok(image) => {
                let ours = image.len() as u64 == self.len && crc32c(&image) == self.crc;
                Ok(ours.then_some((path, image)))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// The name of the list that belongs to `segment`.
pub fn list_path(segment: &Path) -> PathBuf {
    let mut name = segment.as_os_str().to_owned();
    name.push(".replaces");
    name.into()
}

// magic, output length and crc, then per entry length, crc, name length and
// name, then the crc of all bytes before it. Integers are little-endian.
fn encode(output: &[u8], entries: &[Replaced]) -> io::Result<Vec<u8>> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend((output.len() as u64).to_le_bytes());
    bytes.extend(crc32c(output).to_le_bytes());
    for entry in entries {
        let size = u16::try_from(entry.name.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        bytes.extend(entry.len.to_le_bytes());
        bytes.extend(entry.crc.to_le_bytes());
        bytes.extend(size.to_le_bytes());
        bytes.extend(&entry.name);
    }
    bytes.extend(crc32c(&bytes).to_le_bytes());
    Ok(bytes)
}

/// Durably write the list of `segment` before the `output` image is published.
pub(crate) fn write(segment: &Path, output: &[u8], entries: &[Replaced]) -> io::Result<()> {
    let bytes = encode(output, entries)?;
    crate::retire::write_durably(&list_path(segment), &bytes)
}

// The unit of the 255 limit: UTF-16 units on APFS, bytes elsewhere.
fn name_units(name: &std::ffi::OsStr) -> usize {
    match name.to_str() {
        Some(text) if cfg!(target_os = "macos") => text.encode_utf16().count(),
        _ => name.len(),
    }
}

// A file name over 255 units cannot belong to any sidecar file. A path that is
// too long says nothing about the file, which can exist under a shorter path.
pub(crate) fn is_absent(list: &Path, error: &io::Error) -> bool {
    match error.kind() {
        io::ErrorKind::NotFound => true,
        io::ErrorKind::InvalidFilename => {
            list.file_name().is_some_and(|name| name_units(name) > 255)
        }
        _ => false,
    }
}

/// Remove the list of `segment`, but only once the segment itself is gone.
pub(crate) fn remove_orphan(segment: &Path) -> io::Result<()> {
    match fs::symlink_metadata(segment) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // Without a list there is nothing to unlink, so no directory sync.
            let list = list_path(segment);
            match fs::symlink_metadata(&list) {
                Ok(_) => crate::retire::unlink_file(&list),
                Err(error) if is_absent(&list, &error) => Ok(()),
                Err(error) => Err(error),
            }
        }
        Ok(_) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Returns the images that `segment`, holding `output`, stands for.
///
/// A segment without a list, or with a list that was written for another
/// output of the same name, replaces nothing.
pub fn read(segment: &Path, output: &[u8]) -> io::Result<Vec<Replaced>> {
    let list = list_path(segment);
    let bytes = match fs::read(&list) {
        Ok(bytes) => bytes,
        Err(error) if is_absent(&list, &error) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    decode(&bytes, output).ok_or_else(|| {
        let message = format!("{}: damaged replaces list", segment.display());
        io::Error::new(io::ErrorKind::InvalidData, message)
    })
}

fn take<'a, const N: usize>(rest: &mut &'a [u8]) -> Option<&'a [u8; N]> {
    let (head, tail) = rest.split_first_chunk::<N>()?;
    *rest = tail;
    Some(head)
}

fn decode(bytes: &[u8], output: &[u8]) -> Option<Vec<Replaced>> {
    let (body, check) = bytes.split_last_chunk::<4>()?;
    let mut rest = body.strip_prefix(MAGIC)?;
    (u32::from_le_bytes(*check) == crc32c(body)).then_some(())?;
    let len = u64::from_le_bytes(*take(&mut rest)?);
    let crc = u32::from_le_bytes(*take(&mut rest)?);
    let ours = len == output.len() as u64 && crc == crc32c(output);
    let mut entries = Vec::new();
    while !rest.is_empty() {
        let len = u64::from_le_bytes(*take(&mut rest)?);
        let crc = u32::from_le_bytes(*take(&mut rest)?);
        let size = usize::from(u16::from_le_bytes(*take(&mut rest)?));
        let name = rest.get(..size)?.to_vec();
        rest = &rest[size..];
        entries.push(Replaced { name, len, crc });
    }
    Some(if ours { entries } else { Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bbx-replaces-{tag}-{}", std::process::id()));
        fs::create_dir(&dir).expect("create test dir");
        dir
    }

    #[test]
    fn long_segment_name_has_no_list() {
        let dir = test_dir("long");
        let segment = dir.join(format!("{}.seg", "a".repeat(243)));
        let listed = read(&segment, b"x");
        let removed = remove_orphan(&segment);
        fs::remove_dir(&dir).expect("remove test dir");
        assert_eq!(listed.expect("read"), Vec::new());
        removed.expect("remove orphan");
    }

    #[cfg(unix)]
    #[test]
    fn missing_list_needs_no_directory_sync() {
        use std::os::unix::fs::PermissionsExt;

        let dir = test_dir("nosync");
        let mode = |bits| fs::set_permissions(&dir, fs::Permissions::from_mode(bits));
        mode(0o333).expect("deny directory reads");
        let removed = remove_orphan(&dir.join("a.seg"));
        mode(0o755).expect("restore mode");
        fs::remove_dir(&dir).expect("remove test dir");
        removed.expect("remove orphan");
    }

    #[cfg(unix)]
    #[test]
    fn a_list_behind_a_too_long_path_is_not_absent() {
        let dir = test_dir("path");
        let segment = dir.join("a.seg");
        write(&segment, b"x", &[Replaced::new(Path::new("b.seg"), b"y")]).expect("write list");
        // The same file through a path of more than 4096 bytes.
        let listed = read(&dir.join("./".repeat(2500)).join("a.seg"), b"x");
        fs::remove_dir_all(&dir).expect("remove test dir");
        let error = listed.expect_err("the list exists");
        assert_eq!(error.kind(), io::ErrorKind::InvalidFilename);
    }

    // APFS counts 255 UTF-16 units, so this list name of 259 bytes exists.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_non_ascii_list_behind_a_too_long_path_is_not_absent() {
        let dir = test_dir("accent");
        let name = format!("{}.seg", "\u{e9}".repeat(123));
        let entries = [Replaced::new(Path::new("b.seg"), b"y")];
        write(&dir.join(&name), b"x", &entries).expect("write list");
        let listed = read(&dir.join("./".repeat(2500)).join(&name), b"x");
        fs::remove_dir_all(&dir).expect("remove test dir");
        let error = listed.expect_err("the list exists");
        assert_eq!(error.kind(), io::ErrorKind::InvalidFilename);
    }
}
