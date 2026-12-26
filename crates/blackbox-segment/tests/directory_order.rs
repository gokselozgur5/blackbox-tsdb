use blackbox_segment::blocks::{decode_block, encode_block, Sample, SeriesId};
use blackbox_segment::directory::{BlockDirectory, DirectoryEntry};
use blackbox_segment::views::SegmentView;

fn entry(series: u32, offset: u32) -> DirectoryEntry {
    DirectoryEntry {
        series_id: SeriesId(series),
        sample_count: 1,
        min_t_ns: 10,
        max_t_ns: 20,
        offset,
        len: 8,
    }
}

#[test]
fn every_input_permutation_yields_one_canonical_order() {
    // Series 2 sits first in the file so that offset order differs from series order.
    let other = entry(2, 32);
    let low = entry(1, 40);
    let high = entry(1, 48);
    for input in [
        [low, high, other],
        [low, other, high],
        [high, low, other],
        [high, other, low],
        [other, low, high],
        [other, high, low],
    ] {
        let directory = BlockDirectory::new(input.to_vec(), 32..56).unwrap();
        assert_eq!(directory.entries(), &[low, high, other], "{input:?}");
        let selected: Vec<_> = directory
            .select(SeriesId(1), i64::MIN, i64::MAX)
            .copied()
            .collect();
        assert_eq!(selected, [low, high], "{input:?}");
    }
}

fn crc32c(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

/// Frame one single-sample block per `(series, t_ns, value)`, in write order.
fn image(flushes: [(u32, i64, f64); 5]) -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([10i64, 20].into_iter().flat_map(i64::to_le_bytes));
    bytes.extend(5u32.to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let mut directory = Vec::new();
    for (series, t_ns, value) in flushes {
        let series_id = SeriesId(series);
        let block = encode_block(series_id, &[Sample { t_ns, value }]).unwrap();
        let entry = DirectoryEntry {
            series_id,
            sample_count: 1,
            min_t_ns: t_ns,
            max_t_ns: t_ns,
            offset: bytes.len() as u32,
            len: block.len() as u32,
        };
        directory.extend(entry.to_bytes());
        bytes.extend(block);
    }
    let index = bytes.len() as u64;
    bytes.extend(&directory);
    bytes.extend(index.to_le_bytes());
    bytes.extend(crc32c(&directory).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

fn lookup(image: &[u8], series: u32) -> Vec<(i64, f64)> {
    let view = SegmentView::open(image).unwrap();
    view.cursor(SeriesId(series), i64::MIN, i64::MAX)
        .flat_map(|(_, block)| decode_block(block).unwrap().samples)
        .map(|sample| (sample.t_ns, sample.value))
        .collect()
}

#[test]
fn interleaved_write_order_frames_a_valid_segment() {
    let bytes = image([
        (2, 20, 5.0),
        (1, 20, 3.0),
        (2, 10, 4.0),
        (1, 10, 1.0),
        (1, 10, 2.0),
    ]);
    let view = SegmentView::open(&bytes).unwrap();
    assert_eq!(view.header().block_count, 5);
}

#[test]
fn per_channel_flush_order_does_not_change_lookups() {
    // Each channel keeps its own order; only the interleaving and time order differ.
    let first = image([
        (1, 10, 1.0),
        (1, 10, 2.0),
        (1, 20, 3.0),
        (2, 10, 4.0),
        (2, 20, 5.0),
    ]);
    let second = image([
        (2, 20, 5.0),
        (1, 20, 3.0),
        (2, 10, 4.0),
        (1, 10, 1.0),
        (1, 10, 2.0),
    ]);
    assert_ne!(first, second);
    for bytes in [first, second] {
        assert_eq!(lookup(&bytes, 1), [(10, 1.0), (10, 2.0), (20, 3.0)]);
        assert_eq!(lookup(&bytes, 2), [(10, 4.0), (20, 5.0)]);
    }
}

#[test]
fn many_equal_bounds_keep_offset_order() {
    // Enough ties that an unstable sort without the offset key reorders them.
    let mut expected = Vec::new();
    for series in 0..2 {
        expected.extend((0..32).map(|i| entry(series, 32 + 8 * (2 * i + series))));
    }
    let reversed: Vec<_> = expected.iter().rev().copied().collect();
    for input in [expected.clone(), reversed] {
        let directory = BlockDirectory::new(input, 32..544).unwrap();
        assert_eq!(directory.entries(), expected);
    }
}
