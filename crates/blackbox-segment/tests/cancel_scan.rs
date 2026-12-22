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

fn image() -> (Vec<u8>, [DirectoryEntry; 2]) {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([0i64, 101].into_iter().flat_map(i64::to_le_bytes));
    bytes.extend(2u32.to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let entries = [0, 100].map(|first| {
        let samples = [first, first + 1].map(|t_ns| Sample { t_ns, value: 1.0 });
        let block = encode_block(SERIES, &samples).unwrap();
        let entry = DirectoryEntry {
            series_id: SERIES,
            sample_count: 2,
            min_t_ns: first,
            max_t_ns: first + 1,
            offset: bytes.len() as u32,
            len: block.len() as u32,
        };
        bytes.extend(block);
        entry
    });
    let index = bytes.len();
    bytes.extend(entries.iter().flat_map(|entry| entry.to_bytes()));
    let crc = checksum(&bytes[index..]);
    bytes.extend((index as u64).to_le_bytes());
    bytes.extend(crc.to_le_bytes());
    bytes.extend(b"GESB");
    (bytes, entries)
}

#[test]
fn fixture_opens_as_a_two_block_segment() {
    let (bytes, _) = image();
    let view = IndexedSegmentView::open(&bytes).unwrap();
    assert_eq!(view.scan_series(SERIES, 0, 101).unwrap().count(), 4);
}
