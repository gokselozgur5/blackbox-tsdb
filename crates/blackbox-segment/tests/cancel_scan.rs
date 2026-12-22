use blackbox_segment::{
    blocks::{encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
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

#[test]
fn limit_stops_at_the_block_boundary() {
    let (original, [_, later]) = image();
    let mut bytes = original.clone();
    bytes[later.offset as usize] ^= 1;
    let view = IndexedSegmentView::open(&bytes).unwrap();
    let mut scan = view.scan_series_limited(SERIES, 0, 101, 2).unwrap();
    assert_eq!(
        scan.next(),
        Some(Ok(Sample {
            t_ns: 0,
            value: 1.0
        }))
    );
    assert_eq!(
        scan.next(),
        Some(Ok(Sample {
            t_ns: 1,
            value: 1.0
        }))
    );
    assert!(scan.next().is_none());
    drop(scan);
    assert!(matches!(
        view.scan_series_limited(SERIES, 0, 101, 3).unwrap().nth(2),
        Some(Err(SegmentError::Block { offset, .. })) if offset == later.offset
    ));

    drop(view);
    bytes.copy_from_slice(&original);
    assert_eq!(bytes, original);
}

#[test]
fn zero_limit_skips_the_first_block() {
    let (mut bytes, [first, _]) = image();
    bytes[first.offset as usize] ^= 1;
    let view = IndexedSegmentView::open(&bytes).unwrap();
    assert_eq!(
        view.scan_series_limited(SERIES, 0, 101, 0).unwrap().count(),
        0
    );
    assert!(matches!(
        view.scan_series_limited(SERIES, 0, 101, 1).unwrap().next(),
        Some(Err(SegmentError::Block { offset, .. })) if offset == first.offset
    ));
}
