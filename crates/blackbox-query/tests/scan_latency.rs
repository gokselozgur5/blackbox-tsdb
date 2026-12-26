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
