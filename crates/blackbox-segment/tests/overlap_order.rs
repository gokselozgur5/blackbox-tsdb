//! Range scans return time order when blocks of one series overlap.

use blackbox_segment::{
    blocks::{encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
    views::IndexedSegmentView,
};

const SERIES: SeriesId = SeriesId(1);

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

/// Seal blocks in directory order; each value is its block index.
fn image(blocks: &[&[i64]]) -> Vec<u8> {
    let times = || blocks.iter().flat_map(|block| block.iter().copied());
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    let bounds = [times().min().unwrap(), times().max().unwrap()];
    bytes.extend(bounds.into_iter().flat_map(i64::to_le_bytes));
    bytes.extend((blocks.len() as u32).to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut directory = Vec::new();
    for (index, block_times) in blocks.iter().enumerate() {
        let value = index as f64;
        let samples: Vec<_> = block_times
            .iter()
            .map(|&t_ns| Sample { t_ns, value })
            .collect();
        let block = encode_block(SERIES, &samples).unwrap();
        let entry = DirectoryEntry {
            series_id: SERIES,
            sample_count: samples.len() as u32,
            min_t_ns: block_times[0],
            max_t_ns: block_times[block_times.len() - 1],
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

fn scan(blocks: &[&[i64]], reverse: bool) -> Vec<(i64, f64)> {
    let bytes = image(blocks);
    let view = IndexedSegmentView::open(&bytes).unwrap();
    let pair = |sample: Result<Sample, _>| {
        let sample: Sample = sample.unwrap();
        (sample.t_ns, sample.value)
    };
    if reverse {
        let scan = view.scan_series_reverse(SERIES, i64::MIN, i64::MAX);
        scan.unwrap().map(pair).collect()
    } else {
        let scan = view.scan_series(SERIES, i64::MIN, i64::MAX);
        scan.unwrap().map(pair).collect()
    }
}

#[test]
fn forward_scan_merges_a_nested_block() {
    let actual = scan(&[&[100, 200], &[150, 160]], false);
    assert_eq!(actual, [(100, 0.0), (150, 1.0), (160, 1.0), (200, 0.0)]);
}

#[test]
fn a_block_opened_mid_scan_bounds_the_block_before_it() {
    let blocks: &[&[i64]] = &[&[1, 5], &[2, 3]];
    let expected = [(1, 0.0), (2, 1.0), (3, 1.0), (5, 0.0)];
    assert_eq!(scan(blocks, false), expected);
    let reversed: Vec<_> = expected.into_iter().rev().collect();
    assert_eq!(scan(blocks, true), reversed);
}

#[test]
fn reverse_scan_is_the_exact_reverse_of_the_forward_scan() {
    let cases: [&[&[i64]]; 6] = [
        &[&[100, 200], &[150, 160]],
        &[&[100, 150], &[150, 160]],
        &[&[100, 150], &[120, 150], &[130, 150]],
        &[&[0, 10], &[5, 15], &[12, 20], &[20, 20]],
        &[&[0, 90], &[10, 20], &[15, 40], &[30, 50], &[90, 95]],
        &[&[1, 2], &[3, 4], &[5, 6]],
    ];
    for blocks in cases {
        let forward = scan(blocks, false);
        assert!(forward.is_sorted_by_key(|&(t_ns, value)| (t_ns, value as u64)));
        let mut expected = forward;
        expected.reverse();
        assert_eq!(scan(blocks, true), expected, "{blocks:?}");
    }
}

#[test]
fn repeated_timestamps_across_blocks_are_kept() {
    let actual = scan(&[&[100, 150], &[150, 160]], false);
    assert_eq!(actual, [(100, 0.0), (150, 0.0), (150, 1.0), (160, 1.0)]);
}

#[test]
fn a_long_chain_of_overlaps_does_not_grow_the_heap() {
    let peak = |count: i64, reverse: bool| {
        // Each block overlaps only its neighbours.
        let times: Vec<[i64; 2]> = (0..count).map(|i| [i * 10, i * 10 + 15]).collect();
        let blocks: Vec<&[i64]> = times.iter().map(|block| &block[..]).collect();
        let bytes = image(&blocks);
        let view = IndexedSegmentView::open(&bytes).unwrap();
        let heap = allocation_counter::measure(|| {
            let found = if reverse {
                let scan = view.scan_series_reverse(SERIES, i64::MIN, i64::MAX);
                scan.unwrap().map(Result::unwrap).count()
            } else {
                let scan = view.scan_series(SERIES, i64::MIN, i64::MAX);
                scan.unwrap().map(Result::unwrap).count()
            };
            assert_eq!(found, count as usize * 2);
        });
        heap.bytes_max
    };
    for reverse in [false, true] {
        assert_eq!(peak(64, reverse), peak(4, reverse));
    }
}

#[test]
fn a_nested_block_does_not_make_the_reverse_heap_grow() {
    let peak = |count: i64| {
        // Only the first two blocks overlap.
        let mut times = vec![[0, 9], [3, 5]];
        times.extend((1..count).map(|i| [i * 10, i * 10 + 5]));
        let blocks: Vec<&[i64]> = times.iter().map(|block| &block[..]).collect();
        let bytes = image(&blocks);
        let view = IndexedSegmentView::open(&bytes).unwrap();
        let heap = allocation_counter::measure(|| {
            let scan = view.scan_series_reverse(SERIES, i64::MIN, i64::MAX);
            let found = scan.unwrap().map(Result::unwrap).count();
            assert_eq!(found, blocks.len() * 2);
        });
        heap.bytes_max
    };
    assert_eq!(peak(1024), peak(4));
}
