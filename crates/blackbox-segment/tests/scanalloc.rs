#![cfg(not(debug_assertions))]

use std::hint::black_box;

#[test]
fn allocation_counter_detects_a_heap_allocation() {
    let value = black_box(42_u64);
    let allocations = allocation_counter::measure(|| {
        let boxed = Box::new(value);
        black_box(&boxed);
    });
    assert_eq!(allocations.count_total, 1);
    assert_eq!(allocations.bytes_total, 8);
}

use blackbox_segment::{
    blocks::{encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
};

const BLOCK_COUNT: u32 = 128;
const SERIES: SeriesId = SeriesId(1);
const LAST_TIME: i64 = BLOCK_COUNT as i64 * 3 - 1;

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

fn segment_image() -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([0i64, LAST_TIME].into_iter().flat_map(i64::to_le_bytes));
    bytes.extend(BLOCK_COUNT.to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());

    let mut directory = Vec::new();
    for index in 0..BLOCK_COUNT {
        let first = i64::from(index) * 3;
        let samples = [first, first + 1, first + 2].map(|t_ns| Sample {
            t_ns,
            value: t_ns as f64 * 2.0 + 1.0,
        });
        let block = encode_block(SERIES, &samples).unwrap();
        let entry = DirectoryEntry {
            series_id: SERIES,
            sample_count: 3,
            min_t_ns: first,
            max_t_ns: first + 2,
            offset: u32::try_from(bytes.len()).unwrap(),
            len: u32::try_from(block.len()).unwrap(),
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
