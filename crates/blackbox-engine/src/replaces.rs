//! The `<output>.replaces` file: the images that a compaction output stands for.

use blackbox_wal::crc32c;
use std::{
    fs,
    io::{self, Write},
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
}

/// The name of the list that belongs to `segment`.
pub fn list_path(segment: &Path) -> PathBuf {
    let mut name = segment.as_os_str().to_owned();
    name.push(".replaces");
    name.into()
}
