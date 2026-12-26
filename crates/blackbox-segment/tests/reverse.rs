use blackbox_segment::{
    blocks::{encode_block, BlockError, Sample, SeriesId},
    directory::DirectoryEntry,
    prune::PruneError,
    views::{IndexedSegmentView, SegmentError},
};

const SERIES: SeriesId = SeriesId(1);

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

/// Seal one block of `(t_ns, value)` pairs per slice into a segment image.
fn image(blocks: &[&[(i64, f64)]]) -> Vec<u8> {
    let times = || blocks.iter().flat_map(|block| block.iter().map(|s| s.0));
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    let bounds = [times().min().unwrap(), times().max().unwrap()];
    bytes.extend(bounds.into_iter().flat_map(i64::to_le_bytes));
    bytes.extend((blocks.len() as u32).to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut directory = Vec::new();
    for pairs in blocks {
        let samples: Vec<_> = pairs
            .iter()
            .map(|&(t_ns, value)| Sample { t_ns, value })
            .collect();
        let block = encode_block(SERIES, &samples).unwrap();
        let entry = DirectoryEntry {
            series_id: SERIES,
            sample_count: pairs.len() as u32,
            min_t_ns: pairs[0].0,
            max_t_ns: pairs[pairs.len() - 1].0,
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

fn two_blocks() -> Vec<u8> {
    image(&[&[(1, 1.0), (2, 2.0), (2, 3.0)], &[(2, 4.0), (3, 5.0)]])
}

fn pairs(samples: impl Iterator<Item = Sample>) -> Vec<(i64, f64)> {
    samples.map(|s| (s.t_ns, s.value)).collect()
}

#[test]
fn descending_scan_keeps_endpoints_and_repeated_timestamps() {
    let bytes = two_blocks();
    let view = IndexedSegmentView::open(&bytes).unwrap();
    let reverse = view.scan_series_reverse(SERIES, 2, 3).unwrap();
    assert_eq!(
        pairs(reverse.map(Result::unwrap)),
        [(3, 5.0), (2, 4.0), (2, 3.0), (2, 2.0)]
    );
}

#[test]
fn every_range_matches_the_forward_scan_reversed() {
    let bytes = two_blocks();
    let view = IndexedSegmentView::open(&bytes).unwrap();
    for start in 0..=4 {
        for end in start..=4 {
            let forward = view.scan_series(SERIES, start, end).unwrap();
            let mut expected = pairs(forward.map(Result::unwrap));
            expected.reverse();
            let reverse = view.scan_series_reverse(SERIES, start, end).unwrap();
            assert_eq!(pairs(reverse.map(Result::unwrap)), expected);
        }
    }
}

#[test]
fn peak_heap_use_is_one_decoded_block() {
    let times: Vec<[(i64, f64); 3]> = (0..64)
        .map(|i| [0, 1, 2].map(|j| (i * 3 + j, 0.0)))
        .collect();
    let blocks: Vec<&[(i64, f64)]> = times.iter().map(|block| &block[..]).collect();
    let bytes = image(&blocks);
    let view = IndexedSegmentView::open(&bytes).unwrap();
    let mut count = 0;
    let heap = allocation_counter::measure(|| {
        let reverse = view.scan_series_reverse(SERIES, 0, 191).unwrap();
        count = reverse.map(Result::unwrap).count();
    });
    assert_eq!(count, 192);
    assert_eq!(heap.bytes_max, 3 * std::mem::size_of::<Sample>() as u64);
}

#[test]
fn a_bad_block_yields_one_error_and_the_scan_continues() {
    let mut bytes = two_blocks();
    // Damage the checksum of the first block, which a descending scan reads last.
    bytes[32] ^= 1;
    let view = IndexedSegmentView::open(&bytes).unwrap();
    let mut reverse = view.scan_series_reverse(SERIES, 2, 3).unwrap();
    assert_eq!(reverse.next().unwrap().unwrap().value, 5.0);
    assert_eq!(reverse.next().unwrap().unwrap().value, 4.0);
    assert!(matches!(
        reverse.next(),
        Some(Err(SegmentError::Block {
            offset: 32,
            error: BlockError::ChecksumMismatch { .. },
        }))
    ));
    assert!(reverse.next().is_none());
    assert!(matches!(
        view.scan_series_reverse(SERIES, 3, 2),
        Err(PruneError::ReversedBounds {
            start_ns: 3,
            end_ns: 2
        })
    ));
}

#[test]
fn reverse_scan_reports_the_same_block_error_as_the_forward_scan() {
    let mut bytes = image(&[&[(0, 0.0), (0, 0.0), (0, 0.0)]]);
    let index = bytes.len() - 16 - 32;
    // Declare two samples and turn the third value record into a window reuse.
    bytes[40..44].copy_from_slice(&2u32.to_le_bytes());
    let bit_len = u32::from_le_bytes(bytes[44..48].try_into().unwrap()) + 1;
    bytes[44..48].copy_from_slice(&bit_len.to_le_bytes());
    bytes[index - 1] = 0x40;
    let crc = checksum(&bytes[36..index]);
    bytes[32..36].copy_from_slice(&crc.to_le_bytes());
    bytes[index + 4..index + 8].copy_from_slice(&2u32.to_le_bytes());
    let footer = index + 32;
    let crc = checksum(&bytes[index..footer]);
    bytes[footer + 8..footer + 12].copy_from_slice(&crc.to_le_bytes());
    let view = IndexedSegmentView::open(&bytes).unwrap();
    let forward: Vec<_> = view.scan_series(SERIES, 0, 0).unwrap().collect();
    let reverse: Vec<_> = view.scan_series_reverse(SERIES, 0, 0).unwrap().collect();
    let error = BlockError::InvalidSampleCount;
    assert_eq!(forward, [Err(SegmentError::Block { offset: 32, error })]);
    assert_eq!(reverse, forward);
}
