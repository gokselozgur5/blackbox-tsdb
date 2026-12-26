use blackbox_segment::{
    blocks::{decode_block, encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
    prune::PruneError,
    views::IndexedSegmentView,
};

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

fn append_block<const N: usize>(bytes: &mut Vec<u8>, id: u32, times: [i64; N]) -> DirectoryEntry {
    let series_id = SeriesId(id);
    let samples = times.map(|t_ns| Sample {
        t_ns,
        value: f64::from_bits(bytes.len() as u64 + t_ns as u64),
    });
    let block = encode_block(series_id, &samples).unwrap();
    let entry = DirectoryEntry {
        series_id,
        sample_count: samples.len() as u32,
        min_t_ns: times[0],
        max_t_ns: times[N - 1],
        offset: bytes.len() as u32,
        len: block.len() as u32,
    };
    bytes.extend(block);
    entry
}

#[test]
fn fixture_block_has_expected_bounds_and_checksum() {
    assert_eq!(checksum(b"123456789"), 0xe306_9283);
    let mut bytes = Vec::new();
    let entry = append_block(&mut bytes, 1, [3, 3, 5]);
    let decoded = decode_block(&bytes).unwrap();
    assert_eq!(decoded.bounds(), Some((entry.min_t_ns, entry.max_t_ns)));
}

fn image() -> (Vec<u8>, Vec<DirectoryEntry>) {
    let blocks = [
        (1, [3, 3, 5]),
        (2, [1, 2, 3]),
        (1, [0, 2, 3]),
        (1, [29, 30, 31]),
    ];
    image_of([0, 31], &blocks)
}

fn image_of<const N: usize>(
    bounds: [i64; 2],
    blocks: &[(u32, [i64; N])],
) -> (Vec<u8>, Vec<DirectoryEntry>) {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend(bounds.into_iter().flat_map(i64::to_le_bytes));
    bytes.extend((blocks.len() as u32).to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut entries = Vec::new();
    for &(id, times) in blocks {
        entries.push(append_block(&mut bytes, id, times));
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
fn projection_matches_full_scan_across_overlapping_blocks() {
    let (bytes, _) = image();
    let view = IndexedSegmentView::open(&bytes).unwrap();
    let series = SeriesId(1);
    let full = view
        .scan_series(series, 2, 3)
        .unwrap()
        .map(|sample| sample.map(|sample| sample.t_ns))
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let projected = view
        .scan_series_timestamps(series, 2, 3)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(projected, full);
    assert_eq!(projected, [2, 3, 3, 3]);
    assert!(matches!(
        view.scan_series_timestamps(series, 3, 2),
        Err(PruneError::ReversedBounds {
            start_ns: 3,
            end_ns: 2
        })
    ));
}

#[test]
fn projection_merges_interleaved_blocks_in_time_order() {
    let (bytes, _) = image_of([100, 200], &[(1, [100, 200]), (1, [150, 160])]);
    let view = IndexedSegmentView::open(&bytes).unwrap();
    for (start, end, expected) in [
        (i64::MIN, i64::MAX, &[100, 150, 160, 200][..]),
        (150, 160, &[150, 160][..]),
    ] {
        let full = view
            .scan_series(SeriesId(1), start, end)
            .unwrap()
            .map(|sample| sample.map(|sample| sample.t_ns))
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let projected = view
            .scan_series_timestamps(SeriesId(1), start, end)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(full, expected);
        assert_eq!(projected, full);
    }
}

#[test]
fn projection_reports_selected_xor_corruption_and_continues() {
    let (original, entries) = image();
    let mut bytes = original.clone();
    let entry = entries[2];
    let start = entry.offset as usize;
    let end = start + entry.len as usize;
    let timestamp_bits = u32::from_le_bytes(bytes[start + 16..start + 20].try_into().unwrap());
    let xor_start = start + 20 + timestamp_bits.div_ceil(8) as usize;

    // Reuse an XOR window on the second value before any window has been defined.
    bytes[xor_start + 8] = 0x80;
    let crc = checksum(&bytes[start + 4..end]);
    bytes[start..start + 4].copy_from_slice(&crc.to_le_bytes());
    // A bad checksum in another series must not affect the selected series.
    bytes[entries[1].offset as usize] ^= 1;

    let view = IndexedSegmentView::open(&bytes).unwrap();
    let mut scan = view.scan_series_timestamps(SeriesId(1), 2, 3).unwrap();
    assert!(matches!(
        scan.next(),
        Some(Err(blackbox_segment::views::SegmentError::Block {
            offset,
            error: blackbox_segment::blocks::BlockError::ValueDecode(_),
        })) if offset == entry.offset
    ));
    assert_eq!(scan.collect::<Result<Vec<_>, _>>().unwrap(), [3, 3]);

    let good = IndexedSegmentView::open(&original).unwrap();
    assert_eq!(
        good.scan_series_timestamps(SeriesId(1), 2, 3)
            .unwrap()
            .count(),
        4
    );
}
