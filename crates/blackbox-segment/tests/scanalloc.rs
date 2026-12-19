#![cfg(not(debug_assertions))]

use std::hint::black_box;

use blackbox_segment::{
    blocks::{encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
    views::{IndexedSegmentView, SegmentError},
};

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

fn summarize(
    mut cursor: impl Iterator<Item = Result<Sample, SegmentError>>,
) -> Result<(usize, u64), SegmentError> {
    cursor.try_fold((0, 0_u64), |(count, checksum), sample| {
        let sample = sample?;
        let record = (sample.t_ns as u64).rotate_left(32) ^ sample.value.to_bits();
        Ok((count + 1, checksum.rotate_left(1).wrapping_add(record)))
    })
}

#[test]
fn scan_across_short_blocks_allocates_nothing() {
    let image = segment_image();
    let view = IndexedSegmentView::open(&image).unwrap();
    let (start, end) = (1, LAST_TIME - 1);
    // The inclusive interval is 1 through 382, with values equal to 2t + 1.
    let expected = (382, 0xae11_1aea_bfe0_1ffc);
    let warmup = view.scan_series(SERIES, start, end).unwrap();
    assert_eq!(summarize(warmup).unwrap(), expected);

    let cursor = view.scan_series(SERIES, start, end).unwrap();
    let mut summary = Ok((0, 0));
    let allocations = allocation_counter::measure(|| {
        summary = summarize(cursor);
    });

    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let compiler = std::process::Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map_or_else(
            || "unavailable".to_owned(),
            |output| String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        );
    eprintln!(
        "Target {}-{}, rustc on test host {}, release scan over {BLOCK_COUNT} blocks \
         of 3 samples, range {start}..={end}, 1 warm-up scan, 1 measured scan, \
         yielded {} samples, {} allocations",
        std::env::consts::ARCH,
        std::env::consts::OS,
        compiler,
        summary.as_ref().map_or(0, |(count, _)| *count),
        allocations.count_total,
    );

    assert_eq!(summary.unwrap(), expected);
    assert_eq!(allocations.count_total, 0, "{allocations:?}");
}

#[test]
fn scan_handles_a_single_block_boundary_timestamp_and_an_empty_range() {
    let image = segment_image();
    let view = IndexedSegmentView::open(&image).unwrap();
    let mut cursor = view.scan_series(SERIES, 3, 3).unwrap();
    let sample = cursor.next().unwrap().unwrap();
    assert_eq!(sample.t_ns, 3);
    assert_eq!(sample.value.to_bits(), 7.0_f64.to_bits());
    assert!(cursor.next().is_none());

    let cursor = view.scan_series(SERIES, LAST_TIME + 1, i64::MAX).unwrap();
    let mut summary = Ok((0, 0));
    let allocations = allocation_counter::measure(|| {
        summary = summarize(cursor);
    });
    assert_eq!(summary.unwrap(), (0, 0));
    assert_eq!(allocations.count_total, 0, "{allocations:?}");
}
