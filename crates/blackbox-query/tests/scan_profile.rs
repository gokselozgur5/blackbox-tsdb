//! Scan cost by phase over a sparse and an overlapping block layout.

use blackbox_segment::blocks::{encode_block, Sample, SeriesId};
use blackbox_segment::directory::DirectoryEntry;
use blackbox_segment::views::IndexedSegmentView;

const SPARSE: [[i64; 2]; 3] = [[1, 2], [3, 4], [5, 6]];
const OVERLAPPING: [[i64; 2]; 3] = [[1, 4], [2, 5], [3, 6]];

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

/// One sealed segment of series 1; each block holds the two listed timestamps.
fn image(layout: [[i64; 2]; 3]) -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([1_i64, 6].into_iter().flat_map(i64::to_le_bytes));
    bytes.extend(3_u32.to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut entries = Vec::new();
    for times in layout {
        let samples = times.map(|t_ns| Sample {
            t_ns,
            value: t_ns as f64,
        });
        let block = encode_block(SeriesId(1), &samples).expect("block");
        entries.push(DirectoryEntry {
            series_id: SeriesId(1),
            sample_count: 2,
            min_t_ns: times[0],
            max_t_ns: times[1],
            offset: bytes.len() as u32,
            len: block.len() as u32,
        });
        bytes.extend(block);
    }
    let index = bytes.len();
    bytes.extend(entries.iter().flat_map(|entry| entry.to_bytes()));
    let crc = checksum(&bytes[index..]);
    bytes.extend((index as u64).to_le_bytes());
    bytes.extend(crc.to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

/// The reference result: a plain filter over the input samples.
fn expected() -> Vec<Sample> {
    (1..=6)
        .map(|t_ns| Sample {
            t_ns,
            value: t_ns as f64,
        })
        .filter(|sample| (3..=4).contains(&sample.t_ns))
        .collect()
}

#[test]
fn both_layouts_scan_to_the_filtered_input() {
    for layout in [SPARSE, OVERLAPPING] {
        let image = image(layout);
        let view = IndexedSegmentView::open(&image).expect("view");
        let rows = view.scan_series(SeriesId(1), 3, 4).expect("scan");
        let rows: Result<Vec<_>, _> = rows.collect();
        assert_eq!(rows.expect("rows"), expected(), "{layout:?}");
    }
}
