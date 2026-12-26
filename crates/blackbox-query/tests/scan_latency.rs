//! Correctness of indexed scans over ten thousand sealed samples.

use blackbox_query::selection_scan::scan_selection;
use blackbox_segment::blocks::{encode_block, Sample, SeriesId};
use blackbox_segment::directory::DirectoryEntry;

const SAMPLES: i64 = 10_000;
const BLOCK: usize = 500;

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

/// Samples of one series at t = 0..10000, with values unique to the series.
fn samples(id: u32) -> Vec<Sample> {
    (0..SAMPLES)
        .map(|t_ns| Sample {
            t_ns,
            value: (t_ns + i64::from(id) * SAMPLES) as f64,
        })
        .collect()
}

/// One sealed segment holding series 1, then series 2, in blocks of 500.
fn image() -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend(0_i64.to_le_bytes());
    bytes.extend((SAMPLES - 1).to_le_bytes());
    let blocks = 2 * SAMPLES as usize / BLOCK;
    bytes.extend((blocks as u32).to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut entries = Vec::new();
    for series_id in [SeriesId(1), SeriesId(2)] {
        for chunk in samples(series_id.0).chunks(BLOCK) {
            let block = encode_block(series_id, chunk).expect("block");
            entries.push(DirectoryEntry {
                series_id,
                sample_count: chunk.len() as u32,
                min_t_ns: chunk[0].t_ns,
                max_t_ns: chunk[chunk.len() - 1].t_ns,
                offset: bytes.len() as u32,
                len: block.len() as u32,
            });
            bytes.extend(block);
        }
    }
    let index = bytes.len();
    bytes.extend(entries.iter().flat_map(|entry| entry.to_bytes()));
    let crc = checksum(&bytes[index..]);
    bytes.extend((index as u64).to_le_bytes());
    bytes.extend(crc.to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

fn scan(image: &[u8], start_ns: i64, end_ns: i64) -> Vec<(SeriesId, Sample)> {
    scan_selection(&[image], &[SeriesId(1)], start_ns, end_ns)
        .expect("scan")
        .collect::<Result<Vec<_>, _>>()
        .expect("rows")
}

#[test]
fn range_across_a_block_edge_returns_one_row_from_each_side() {
    let rows = scan(&image(), 499, 500);
    let found: Vec<_> = rows.iter().map(|(id, s)| (id.0, s.t_ns)).collect();
    assert_eq!(found, [(1, 499), (1, 500)]);
}

fn assert_same_rows(actual: &[(SeriesId, Sample)], expected: &[Sample]) {
    for index in 0..actual.len().max(expected.len()) {
        let got = actual.get(index).copied();
        let want = expected.get(index).map(|&sample| (SeriesId(1), sample));
        assert_eq!(got, want, "first differing row is {index}");
    }
}

#[test]
fn full_scan_returns_only_the_selected_series_in_time_order() {
    let rows = scan(&image(), 0, SAMPLES - 1);
    assert_eq!(rows.len(), 10_000);
    assert_same_rows(&rows, &samples(1));
}
