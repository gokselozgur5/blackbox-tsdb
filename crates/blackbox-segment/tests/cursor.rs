use blackbox_segment::{
    blocks::{decode_block, encode_block, BlockError, Sample, SeriesId},
    directory::DirectoryEntry,
    prune::PruneError,
    views::{IndexedSegmentView, SegmentError, SegmentView},
};

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

fn image() -> (Vec<u8>, Vec<DirectoryEntry>) {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([0i64, 31].into_iter().flat_map(i64::to_le_bytes));
    bytes.extend(4u32.to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut entries = Vec::new();
    for (id, times) in [
        (1, [3, 3, 5]),
        (2, [1, 2, 3]),
        (1, [0, 2, 3]),
        (1, [29, 30, 31]),
    ] {
        let series_id = SeriesId(id);
        let samples = times.map(|t_ns| Sample {
            t_ns,
            value: f64::from_bits(bytes.len() as u64 + t_ns as u64),
        });
        let block = encode_block(series_id, &samples).unwrap();
        entries.push(DirectoryEntry {
            series_id,
            sample_count: samples.len() as u32,
            min_t_ns: times[0],
            max_t_ns: times[2],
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
    (bytes, entries)
}

#[test]
fn inclusive_scan_matches_decoded_records_across_block_edges() {
    let (bytes, mut entries) = image();
    let view = IndexedSegmentView::open(&bytes).unwrap();
    entries.sort_by_key(|entry| (entry.min_t_ns, entry.offset));
    let decoded: Vec<_> = entries
        .iter()
        .filter(|entry| entry.series_id == SeriesId(1))
        .flat_map(|entry| {
            let start = entry.offset as usize;
            decode_block(&bytes[start..start + entry.len as usize])
                .unwrap()
                .samples
        })
        .collect();

    for (start, end) in [(2, 4), (3, 3), (0, 0), (31, 31), (6, 28)] {
        let expected: Vec<_> = decoded
            .iter()
            .copied()
            .filter(|sample| (start..=end).contains(&sample.t_ns))
            .collect();
        let actual = view
            .scan_series(SeriesId(1), start, end)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(actual, expected);
    }
    assert_eq!(view.scan_series(SeriesId(0), 0, 31).unwrap().count(), 0);
    assert!(matches!(
        view.scan_series(SeriesId(1), 4, 3),
        Err(PruneError::ReversedBounds {
            start_ns: 4,
            end_ns: 3
        })
    ));
}

#[test]
fn scans_report_selected_corruption_and_skip_unrelated_payloads() {
    let (mut bytes, entries) = image();
    // Corrupt the selected block, another series, and a disjoint time range.
    for index in [0, 1, 3] {
        bytes[entries[index].offset as usize] ^= 1;
    }
    assert!(matches!(
        SegmentView::open(&bytes),
        Err(SegmentError::Block {
            error: BlockError::ChecksumMismatch { .. },
            ..
        })
    ));
    let view = IndexedSegmentView::open(&bytes).unwrap();
    let mut scan = view.scan_series(SeriesId(1), 2, 4).unwrap();
    assert_eq!(scan.next().unwrap().unwrap().t_ns, 2);
    assert_eq!(scan.next().unwrap().unwrap().t_ns, 3);
    assert!(matches!(
        scan.next(),
        Some(Err(SegmentError::Block {
            offset,
            error: BlockError::ChecksumMismatch { .. },
        })) if offset == entries[0].offset
    ));
    assert!(scan.next().is_none());

    // Selecting either previously skipped block makes the same damage visible.
    for (series_id, time, entry) in [(SeriesId(2), 2, entries[1]), (SeriesId(1), 30, entries[3])] {
        assert!(matches!(
            view.scan_series(series_id, time, time).unwrap().next(),
            Some(Err(SegmentError::Block {
                offset,
                error: BlockError::ChecksumMismatch { .. },
            })) if offset == entry.offset
        ));
    }
}

#[test]
fn a_selected_metadata_mismatch_yields_one_error_then_scanning_continues() {
    let (mut bytes, entries) = image();
    let footer = bytes.len() - 16;
    let index = u64::from_le_bytes(bytes[footer..footer + 8].try_into().unwrap()) as usize;
    let entry = index + 2 * blackbox_segment::directory::ENTRY_LEN;
    bytes[entry + 4..entry + 8].copy_from_slice(&4u32.to_le_bytes());

    assert_eq!(
        IndexedSegmentView::open(&bytes).unwrap_err(),
        SegmentError::DirectoryChecksumMismatch
    );
    let crc = checksum(&bytes[index..footer]);
    bytes[footer + 8..footer + 12].copy_from_slice(&crc.to_le_bytes());

    let view = IndexedSegmentView::open(&bytes).unwrap();
    let mut scan = view.scan_series(SeriesId(1), 3, 3).unwrap();
    assert_eq!(
        scan.next().unwrap(),
        Err(SegmentError::BlockMetadataMismatch {
            offset: entries[2].offset,
        })
    );
    for _ in 0..2 {
        assert_eq!(scan.next().unwrap().unwrap().t_ns, 3);
    }
    assert!(scan.next().is_none());
}
