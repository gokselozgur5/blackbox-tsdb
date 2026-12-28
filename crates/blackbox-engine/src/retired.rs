//! The `<segment>.retired` file: retention removed this image from the inventory.

use blackbox_wal::crc32c;
use std::{
    io,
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

/// Durably record that `image`, held by `segment`, left the inventory.
pub(crate) fn mark(segment: &Path, image: &[u8]) -> io::Result<()> {
    crate::retire::write_durably(&marker_path(segment), &encode(image))
}
