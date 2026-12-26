use blackbox_query::selection_scan::{scan_selection, SelectionScanError};
use blackbox_segment::blocks::{encode_block, BlockError, Sample, SeriesId};
use blackbox_segment::directory::DirectoryEntry;
use blackbox_segment::prune::PruneError;
use blackbox_segment::views::{IndexedSegmentView, SegmentError};

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

fn image(blocks: &[(u32, &[i64])]) -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    let times = || blocks.iter().flat_map(|(_, times)| times.iter().copied());
    bytes.extend(times().min().unwrap().to_le_bytes());
    bytes.extend(times().max().unwrap().to_le_bytes());
    bytes.extend((blocks.len() as u32).to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut entries = Vec::new();
    for &(id, times) in blocks {
        let series_id = SeriesId(id);
        let samples: Vec<_> = times
            .iter()
            .map(|&t_ns| Sample {
                t_ns,
                value: f64::from(id),
            })
            .collect();
        let block = encode_block(series_id, &samples).unwrap();
        entries.push(DirectoryEntry {
            series_id,
            sample_count: samples.len() as u32,
            min_t_ns: times[0],
            max_t_ns: *times.last().unwrap(),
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
#[test]
fn sealed_fixture_has_segment_magic() {
    assert_eq!(&image(&[(1, &[1, 2]), (2, &[3, 4])])[..4], b"BSEG");
}

#[test]
fn visits_matching_series_across_sealed_segments() {
    let first = image(&[(1, &[1, 2]), (2, &[1, 2])]);
    let second = image(&[(1, &[3, 4]), (3, &[3, 4])]);
    let rows = scan_selection(&[&first, &second], &[SeriesId(1)], 2, 3)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let times: Vec<_> = rows
        .iter()
        .map(|(series, sample)| (series.0, sample.t_ns))
        .collect();
    assert_eq!(times, vec![(1, 2), (1, 3)]);
}

#[test]
fn empty_match_skips_unrelated_blocks() {
    let mut bytes = image(&[(1, &[1, 2]), (2, &[1, 2])]);
    let footer = bytes.len() - 16;
    let index = u64::from_le_bytes(bytes[footer..footer + 8].try_into().unwrap()) as usize;
    let entry = DirectoryEntry::from_bytes(bytes[index + 32..index + 64].try_into().unwrap());
    assert_eq!(entry.series_id, SeriesId(2));
    bytes[entry.offset as usize] ^= 1;
    let empty = scan_selection(&[&bytes], &[], 1, 2)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(empty.is_empty());
    let rows = scan_selection(&[&bytes], &[SeriesId(1)], 1, 2)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|(series, _)| *series == SeriesId(1)));
}

/// Rewrite the second directory entry and its checksum, returning its offset.
fn edit_second_entry(bytes: &mut [u8], edit: impl FnOnce(&mut DirectoryEntry)) -> u32 {
    let footer = bytes.len() - 16;
    let index = u64::from_le_bytes(bytes[footer..footer + 8].try_into().unwrap()) as usize;
    let slot = index + 32..index + 64;
    let mut entry = DirectoryEntry::from_bytes(bytes[slot.clone()].try_into().unwrap());
    edit(&mut entry);
    bytes[slot].copy_from_slice(&entry.to_bytes());
    let crc = checksum(&bytes[index..footer]);
    bytes[footer + 8..footer + 12].copy_from_slice(&crc.to_le_bytes());
    entry.offset
}

/// Replace the header time bounds and the header checksum.
fn edit_header_bounds(bytes: &mut [u8], min_t_ns: i64, max_t_ns: i64) {
    bytes[8..16].copy_from_slice(&min_t_ns.to_le_bytes());
    bytes[16..24].copy_from_slice(&max_t_ns.to_le_bytes());
    let crc = checksum(&bytes[..28]);
    bytes[28..32].copy_from_slice(&crc.to_le_bytes());
}

/// Times of the yielded rows, with errors kept in their positions.
fn scanned(bytes: &[u8]) -> Vec<Result<i64, SelectionScanError>> {
    scan_selection(&[bytes], &[SeriesId(1)], 2, 5)
        .unwrap()
        .map(|item| item.map(|(_, sample)| sample.t_ns))
        .collect()
}

fn three_blocks() -> Vec<u8> {
    image(&[(1, &[1, 2]), (1, &[3, 4]), (1, &[5, 6])])
}

#[test]
fn corrupt_block_gives_one_error_between_its_neighbours() {
    let mut bytes = three_blocks();
    let mut len = 0;
    let offset = edit_second_entry(&mut bytes, |entry| len = entry.len);
    bytes[(offset + len - 1) as usize] ^= 1;
    let rows = scanned(&bytes);
    assert!(
        matches!(
            rows.as_slice(),
            [
                Ok(2),
                Err(SelectionScanError::Segment(SegmentError::Block { offset: bad, .. })),
                Ok(5),
            ] if *bad == offset
        ),
        "{rows:?}"
    );
}

#[test]
fn block_disagreeing_with_its_entry_gives_a_metadata_error() {
    let mut bytes = three_blocks();
    let offset = edit_second_entry(&mut bytes, |entry| entry.max_t_ns = 5);
    let mismatch = SegmentError::BlockMetadataMismatch { offset };
    assert_eq!(
        scanned(&bytes),
        [Ok(2), Err(SelectionScanError::Segment(mismatch)), Ok(5)]
    );
}

#[test]
fn overlapping_blocks_are_yielded_in_time_order() {
    let mut bytes = image(&[(1, &[1, 4]), (1, &[2, 5]), (1, &[3, 4])]);
    assert_eq!(scanned(&bytes), [Ok(2), Ok(3), Ok(4), Ok(4), Ok(5)]);

    // The error stays where the bad block would have been opened.
    let offset = edit_second_entry(&mut bytes, |entry| entry.max_t_ns = 6);
    edit_header_bounds(&mut bytes, 1, 6);
    let mismatch = SegmentError::BlockMetadataMismatch { offset };
    assert_eq!(
        scanned(&bytes),
        [
            Err(SelectionScanError::Segment(mismatch)),
            Ok(3),
            Ok(4),
            Ok(4)
        ]
    );
}

#[test]
fn block_with_data_after_its_last_sample_is_rejected() {
    let mut bytes = image(&[(1, &[2, 3])]);
    let index = bytes.len() - 16 - 32;
    let mut entry = DirectoryEntry::from_bytes(bytes[index..index + 32].try_into().unwrap());
    let start = entry.offset as usize;
    // One more zero byte in the value stream reads as further repeated values.
    let bit_len = u32::from_le_bytes(bytes[start + 12..start + 16].try_into().unwrap()) + 8;
    bytes.insert(index, 0);
    bytes[start + 12..start + 16].copy_from_slice(&bit_len.to_le_bytes());
    entry.len += 1;
    let crc = checksum(&bytes[start + 4..index + 1]);
    bytes[start..start + 4].copy_from_slice(&crc.to_le_bytes());
    bytes[index + 1..index + 33].copy_from_slice(&entry.to_bytes());
    let footer = bytes.len() - 16;
    bytes[footer..footer + 8].copy_from_slice(&(index as u64 + 1).to_le_bytes());
    let crc = checksum(&entry.to_bytes());
    bytes[footer + 8..footer + 12].copy_from_slice(&crc.to_le_bytes());
    let error = SegmentError::Block {
        offset: entry.offset,
        error: BlockError::InvalidSampleCount,
    };
    assert_eq!(scanned(&bytes), [Err(SelectionScanError::Segment(error))]);
}

#[test]
fn block_scan_rejects_reversed_bounds() {
    let bytes = three_blocks();
    let view = IndexedSegmentView::open(&bytes).unwrap();
    assert!(matches!(
        view.scan_series_blocks(SeriesId(1), 5, 2),
        Err(PruneError::ReversedBounds {
            start_ns: 5,
            end_ns: 2
        })
    ));
}
