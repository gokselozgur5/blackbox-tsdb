use blackbox_segment::{
    blocks::{decode_block, encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
    views::IndexedSegmentView,
};

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

fn append_block(bytes: &mut Vec<u8>, id: u32, times: [i64; 3]) -> DirectoryEntry {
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
        max_t_ns: times[2],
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
fn fixture_has_overlapping_blocks_in_scan_order() {
    let (bytes, _) = image();
    let view = IndexedSegmentView::open(&bytes).unwrap();
    let timestamps = view
        .scan_series(SeriesId(1), 2, 3)
        .unwrap()
        .map(|sample| sample.unwrap().t_ns)
        .collect::<Vec<_>>();
    assert_eq!(timestamps, [2, 3, 3, 3]);
}
