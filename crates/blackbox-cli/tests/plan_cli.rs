use blackbox_segment::{blocks, directory::DirectoryEntry};
use blackbox_wal::crc32c;
use std::{fs, path::PathBuf, process::Command};

/// A sealed image that holds one sample at `t_ns`.
fn image(t_ns: i64) -> Vec<u8> {
    let (series_id, value) = (blocks::SeriesId(1), 1.0);
    let block = blocks::encode_block(series_id, &[blocks::Sample { t_ns, value }]).unwrap();
    let mut image = b"BSEG\x01\x00\x00\x00".to_vec();
    image.extend([t_ns.to_le_bytes(), t_ns.to_le_bytes()].concat());
    image.extend(1u32.to_le_bytes());
    image.extend(crc32c(&image).to_le_bytes());
    let (offset, len) = (image.len() as u32, block.len() as u32);
    image.extend(block);
    let entry = DirectoryEntry {
        series_id,
        sample_count: 1,
        min_t_ns: t_ns,
        max_t_ns: t_ns,
        offset,
        len,
    };
    let (index, directory) = (image.len() as u64, entry.to_bytes());
    image.extend(directory);
    image.extend(index.to_le_bytes());
    image.extend(crc32c(&directory).to_le_bytes());
    image.extend(b"GESB");
    image
}
