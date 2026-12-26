//! Restart cost as the unsealed tail grows over one fixed sealed image.

use blackbox_segment::{blocks, directory::DirectoryEntry, footer::SegmentView};
use blackbox_wal::{crc32c, Sample};

const SEALED: i64 = 10_000;

/// Input sample `n` of series 1: the first `SEALED` are sealed, the rest are the tail.
fn sample(n: i64) -> Sample {
    let (t_ns, value) = (n * 100_000, n as f64);
    Sample { t_ns, value }
}

fn sealed_image() -> Vec<u8> {
    let series_id = blocks::SeriesId(1);
    let segment = |Sample { t_ns, value }| blocks::Sample { t_ns, value };
    let samples: Vec<_> = (0..SEALED).map(sample).map(segment).collect();
    let (min_t_ns, max_t_ns) = (sample(0).t_ns, sample(SEALED - 1).t_ns);
    let block = blocks::encode_block(series_id, &samples).unwrap();
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([min_t_ns.to_le_bytes(), max_t_ns.to_le_bytes()].concat());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let entry = DirectoryEntry {
        series_id,
        sample_count: SEALED as u32,
        min_t_ns,
        max_t_ns,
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
fn the_fixed_image_is_a_valid_segment() {
    let image = sealed_image();
    let segment = SegmentView::open(&image).unwrap();
    assert_eq!(segment.directory().entries()[0].sample_count, 10_000);
}
