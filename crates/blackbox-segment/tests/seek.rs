use blackbox_segment::{
    blocks::*,
    directory::DirectoryEntry,
    views::{IndexedSegmentView, SegmentError},
};

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

fn image(blocks: &[&[i64]]) -> Vec<u8> {
    let times = || blocks.iter().copied().flatten().copied();
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend(times().min().unwrap().to_le_bytes());
    bytes.extend(times().max().unwrap().to_le_bytes());
    bytes.extend((blocks.len() as u32).to_le_bytes());
    bytes.extend(crc(&bytes).to_le_bytes());
    let mut index = Vec::new();
    for block in blocks {
        let value = |&t_ns| Sample {
            t_ns,
            value: t_ns as f64,
        };
        let samples: Vec<_> = block.iter().map(value).collect();
        let encoded = encode_block(SeriesId(7), &samples).unwrap();
        let entry = DirectoryEntry {
            series_id: SeriesId(7),
            sample_count: samples.len() as u32,
            min_t_ns: block[0],
            max_t_ns: block[block.len() - 1],
            offset: bytes.len() as u32,
            len: encoded.len() as u32,
        };
        index.extend(entry.to_bytes());
        bytes.extend(encoded);
    }
    let offset = bytes.len() as u64;
    bytes.extend(&index);
    bytes.extend(offset.to_le_bytes());
    bytes.extend(crc(&index).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

#[test]
fn a_target_past_the_last_sample_returns_none() {
    let bytes = image(&[&[100, 200]]);
    let view = IndexedSegmentView::open(&bytes).unwrap();
    assert_eq!(view.seek_series(SeriesId(7), 201).unwrap(), None);
}

fn seek(view: &IndexedSegmentView<'_>, target: i64) -> Option<i64> {
    let found = view.seek_series(SeriesId(7), target).unwrap();
    found.map(|sample| sample.t_ns)
}

#[test]
fn seek_returns_the_earliest_sample_and_never_a_prior_one() {
    let bytes = image(&[&[100, 200], &[50, 60]]);
    let view = IndexedSegmentView::open(&bytes).unwrap();
    assert_eq!(seek(&view, 55), Some(60));
    assert_eq!(seek(&view, 200), Some(200));
    assert_eq!(seek(&view, 201), None);
    assert_eq!(view.seek_series(SeriesId(8), 0).unwrap(), None);
}

#[test]
fn repeated_seeks_match_a_reference_lower_bound_across_sparse_gaps() {
    let blocks: &[&[i64]] = &[&[100, 200], &[50, 60], &[-40, 55, 900], &[500, 500, 501]];
    let bytes = image(blocks);
    let view = IndexedSegmentView::open(&bytes).unwrap();
    let mut reference = blocks.concat();
    reference.sort_unstable();
    let forward = -45..=905;
    for target in forward
        .clone()
        .chain(forward.rev())
        .chain([i64::MIN, i64::MAX])
    {
        let next = reference.partition_point(|&t_ns| t_ns < target);
        assert_eq!(
            seek(&view, target),
            reference.get(next).copied(),
            "{target}"
        );
    }
}

#[test]
fn a_corrupt_candidate_block_is_an_error() {
    let mut bytes = image(&[&[100, 200], &[50, 60]]);
    bytes[32] ^= 1; // First byte of the block holding 100 and 200.
    let view = IndexedSegmentView::open(&bytes).unwrap();
    assert!(matches!(
        view.seek_series(SeriesId(7), 61),
        Err(SegmentError::Block { offset: 32, .. })
    ));
    // A block starting after the match cannot improve it and is not read.
    assert_eq!(seek(&view, 55), Some(60));
}
