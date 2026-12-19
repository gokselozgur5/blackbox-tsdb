use blackbox_segment::{
    blocks::{encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
    views::SegmentView,
};

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

fn image() -> (Vec<u8>, usize) {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([10i64, 20].into_iter().flat_map(i64::to_le_bytes));
    bytes.extend(2u32.to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut directory = Vec::new();
    for t_ns in [20, 10] {
        let series_id = SeriesId(1);
        let block = encode_block(series_id, &[Sample { t_ns, value: 1.0 }]).unwrap();
        directory.extend(
            DirectoryEntry {
                series_id,
                sample_count: 1,
                min_t_ns: t_ns,
                max_t_ns: t_ns,
                offset: bytes.len() as u32,
                len: block.len() as u32,
            }
            .to_bytes(),
        );
        bytes.extend(block);
    }
    let index = bytes.len();
    bytes.extend(&directory);
    bytes.extend((index as u64).to_le_bytes());
    bytes.extend(checksum(&directory).to_le_bytes());
    bytes.extend(b"GESB");
    (bytes, index)
}
#[test]
fn borrows_from_the_image() {
    let (bytes, _) = image();
    let view = SegmentView::open(&bytes).unwrap();
    let (entry, block) = view.cursor(SeriesId(1), 10, 10).next().unwrap();
    assert_eq!(block.as_ptr(), bytes[entry.offset as usize..].as_ptr());
}
