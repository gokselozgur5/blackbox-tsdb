//! Seeded mutations of segment offsets and block bit lengths with fresh checksums.

use blackbox_segment::{
    blocks::{encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
    views::{IndexedSegmentView, SegmentError, SegmentView},
};

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

#[test]
fn checksum_matches_the_castagnoli_vector() {
    assert_eq!(checksum(b"123456789"), 0xe306_9283);
}

/// A sealed image holding one three-sample block for each of two series.
fn image() -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([10i64, 42].into_iter().flat_map(i64::to_le_bytes));
    bytes.extend(2u32.to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut directory = Vec::new();
    for (id, times) in [(1, [10, 11, 15]), (2, [20, 30, 42])] {
        let series_id = SeriesId(id);
        let samples = times.map(|t_ns| Sample {
            t_ns,
            value: t_ns as f64 * 1.5,
        });
        let block = encode_block(series_id, &samples).unwrap();
        let entry = DirectoryEntry {
            series_id,
            sample_count: 3,
            min_t_ns: times[0],
            max_t_ns: times[2],
            offset: bytes.len() as u32,
            len: block.len() as u32,
        };
        directory.extend(entry.to_bytes());
        bytes.extend(block);
    }
    let index = bytes.len() as u64;
    bytes.extend(&directory);
    bytes.extend(index.to_le_bytes());
    bytes.extend(checksum(&directory).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

#[test]
fn unmodified_control_image_opens_and_scans() {
    let bytes = image();
    SegmentView::open(&bytes).unwrap();
    let view = IndexedSegmentView::open(&bytes).unwrap();
    for id in [1, 2] {
        let scan = view.scan_series(SeriesId(id), 0, 100).unwrap();
        assert_eq!(scan.collect::<Result<Vec<_>, _>>().unwrap().len(), 3);
    }
}
