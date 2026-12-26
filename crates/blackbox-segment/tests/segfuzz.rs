//! Seeded mutations of segment offsets and block bit lengths with fresh checksums.

use blackbox_segment::{
    blocks::{encode_block, BlockError, Sample, SeriesId},
    directory::{DirectoryEntry, DirectoryError, ENTRY_LEN},
    views::{IndexedSegmentView, SegmentError, SegmentView},
};
use std::panic::{catch_unwind, AssertUnwindSafe};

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

const FOOTER: usize = 16;
/// Far above what a two-block image needs, far below a length-driven reservation.
const ALLOCATION_LIMIT: u64 = 4096;

/// Recompute the directory CRC for whatever range the footer now names.
fn reseal_footer(bytes: &mut [u8]) {
    let footer = bytes.len() - FOOTER;
    let index = u64::from_le_bytes(bytes[footer..footer + 8].try_into().unwrap());
    if let Some(directory) = usize::try_from(index)
        .ok()
        .and_then(|start| bytes[..footer].get(start..))
    {
        let crc = checksum(directory);
        bytes[footer + 8..footer + 12].copy_from_slice(&crc.to_le_bytes());
    }
}

/// Run one open or scan and bound what it holds on the heap at any time.
fn bounded<T>(input: &str, run: impl FnOnce() -> T) -> T {
    let mut outcome = None;
    let caught = AssertUnwindSafe(|| outcome = Some(run()));
    let mut panicked = false;
    let used = allocation_counter::measure(|| panicked = catch_unwind(caught).is_err());
    assert!(!panicked, "first failing input: {input}: panicked");
    assert!(
        used.bytes_max <= ALLOCATION_LIMIT,
        "first failing input: {input}: held {} bytes",
        used.bytes_max
    );
    outcome.unwrap()
}

/// Require both views to reject the image for a reason other than a checksum.
fn assert_rejected(input: &str, bytes: &[u8]) {
    let (full, indexed) = bounded(input, || {
        let full = SegmentView::open(bytes).map(drop);
        (full, IndexedSegmentView::open(bytes).map(drop))
    });
    for result in [full, indexed] {
        assert!(
            matches!(&result, Err(error) if !matches!(error,
                SegmentError::DirectoryChecksumMismatch | SegmentError::HeaderChecksumMismatch)),
            "first failing input: {input}: got {result:?}"
        );
    }
}

#[test]
fn extents_past_the_block_region_are_rejected_after_resealing() {
    let control = image();
    let footer = control.len() - FOOTER;
    let index = footer - 2 * ENTRY_LEN;
    let past = [index as u32, footer as u32, control.len() as u32, u32::MAX];
    for field in [24, 28, ENTRY_LEN + 24, ENTRY_LEN + 28] {
        for value in past {
            let mut bytes = control.clone();
            bytes[index + field..][..4].copy_from_slice(&value.to_le_bytes());
            reseal_footer(&mut bytes);
            let input = format!("directory byte {field} = {value}");
            assert_rejected(&input, &bytes);
            assert!(
                matches!(
                    SegmentView::open(&bytes),
                    Err(SegmentError::Directory(
                        DirectoryError::ExtentOutsideBlockRegion { .. }
                            | DirectoryError::ExtentOverflow { .. }
                    ))
                ),
                "first failing input: {input}: bounds check not reached"
            );
        }
    }
}

#[test]
fn moved_footer_index_offsets_are_rejected_after_resealing() {
    let control = image();
    let footer = control.len() - FOOTER;
    let index = footer - 2 * ENTRY_LEN;
    let edges = [control.len() as u64, u64::from(u32::MAX), 1 << 32, u64::MAX];
    for value in (0..=footer as u64 + 1).chain(edges) {
        if value == index as u64 {
            continue;
        }
        let mut bytes = control.clone();
        bytes[footer..][..8].copy_from_slice(&value.to_le_bytes());
        reseal_footer(&mut bytes);
        assert_rejected(&format!("footer index offset = {value}"), &bytes);
    }
}

/// The file offsets and lengths of the blocks in a control image.
fn extents(bytes: &[u8]) -> Vec<(usize, usize)> {
    let view = SegmentView::open(bytes).unwrap();
    view.blocks()
        .map(|(entry, _)| (entry.offset as usize, entry.len as usize))
        .collect()
}

/// Require open and both scans to report a block error other than a checksum.
fn assert_block_rejected(input: &str, bytes: &[u8], series: u32) {
    let errors = bounded(input, || {
        let view = IndexedSegmentView::open(bytes).unwrap();
        let id = SeriesId(series);
        let samples = view.scan_series(id, 0, 100).unwrap();
        let times = view.scan_series_timestamps(id, 0, 100).unwrap();
        let sample = samples.filter_map(Result::err).next();
        let time = times.filter_map(Result::err).next();
        [SegmentView::open(bytes).err(), sample, time]
    });
    for error in errors {
        assert!(
            matches!(&error, Some(SegmentError::Block { error, .. })
                if !matches!(error, BlockError::ChecksumMismatch { .. })),
            "first failing input: {input}: got {error:?}"
        );
    }
}

#[test]
#[should_panic(expected = "ChecksumMismatch")]
fn block_assertion_refuses_a_stale_checksum() {
    let mut bytes = image();
    let (start, _) = extents(&bytes)[0];
    bytes[start] ^= 1;
    assert_block_rejected("stale block checksum", &bytes, 1);
}

#[test]
fn nested_bit_lengths_are_rejected_with_a_fresh_block_checksum() {
    let control = image();
    for (series, (start, len)) in (1..).zip(extents(&control)) {
        // Block payload bit length, then the timestamp stream bit length.
        for field in [12, 16] {
            let at = start + field;
            let old = u32::from_le_bytes(control[at..][..4].try_into().unwrap());
            let edges = [0, 1 << 31, u32::MAX - 31, u32::MAX];
            for value in (0..=len as u32 * 8 + 16).chain(edges) {
                if value == old {
                    continue;
                }
                let mut bytes = control.clone();
                bytes[at..][..4].copy_from_slice(&value.to_le_bytes());
                let crc = checksum(&bytes[start + 4..start + len]);
                bytes[start..][..4].copy_from_slice(&crc.to_le_bytes());
                let input = format!("series {series} block byte {field} = {value}");
                assert_block_rejected(&input, &bytes, series);
            }
        }
    }
}

#[test]
fn seeded_wide_extent_values_are_rejected_after_resealing() {
    let control = image();
    let index = control.len() - FOOTER - 2 * ENTRY_LEN;
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for case in 0..2048 {
        let pick = random() as usize;
        let at = index + [24, 28][pick % 2] + ENTRY_LEN * (pick / 2 % 2);
        let value = random() as u32;
        let mut bytes = control.clone();
        bytes[at..][..4].copy_from_slice(&value.to_le_bytes());
        if bytes == control {
            continue;
        }
        reseal_footer(&mut bytes);
        assert_rejected(&format!("case {case}: byte {at} = {value}"), &bytes);
    }
}
