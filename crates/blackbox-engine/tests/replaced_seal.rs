//! A segment whose seal was retried under another name.

use blackbox_segment::{blocks, directory::DirectoryEntry, footer::SegmentView};
use blackbox_wal::crc32c;

/// A segment image holding one sample of series 1 at time 100.
fn image() -> Vec<u8> {
    let series_id = blocks::SeriesId(1);
    let (t_ns, value) = (100_i64, 1.0);
    let block = blocks::encode_block(series_id, &[blocks::Sample { t_ns, value }]).unwrap();
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([t_ns.to_le_bytes(), t_ns.to_le_bytes()].concat());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let entry = DirectoryEntry {
        series_id,
        sample_count: 1,
        min_t_ns: t_ns,
        max_t_ns: t_ns,
        offset: bytes.len() as u32,
        len: block.len() as u32,
    };
    bytes.extend(block);
    let start = bytes.len() as u64;
    bytes.extend(entry.to_bytes());
    bytes.extend(start.to_le_bytes());
    bytes.extend(crc32c(&entry.to_bytes()).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

#[test]
fn the_built_image_is_a_readable_segment() {
    assert!(SegmentView::open(&image()).is_ok());
}
