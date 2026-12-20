use blackbox_segment::footer::SegmentView;

const TWO_SERIES: &[u8] = include_bytes!("fixtures/segv1-two-series.bin");
const PADDED: &[u8] = include_bytes!("fixtures/segv1-padded.bin");

fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte.reverse_bits()) << 24;
        for _ in 0..8 {
            let high_bit = crc & (1 << 31);
            crc <<= 1;
            if high_bit != 0 {
                crc ^= 0x1edc_6f41;
            }
        }
    }
    !crc.reverse_bits()
}

#[test]
fn golden_files_open_as_checked_v1_segments() {
    assert_eq!(checksum(b"123456789"), 0xe306_9283);
    assert_eq!(&TWO_SERIES[..4], b"BSEG");
    assert_eq!(&TWO_SERIES[TWO_SERIES.len() - 4..], b"GESB");
    assert_eq!(u16::from_le_bytes(TWO_SERIES[4..6].try_into().unwrap()), 1);
    assert_eq!(
        u32::from_le_bytes(TWO_SERIES[28..32].try_into().unwrap()),
        checksum(&TWO_SERIES[..28])
    );
    let view = SegmentView::open(TWO_SERIES).unwrap();
    assert_eq!(view.header().block_count, 2);
    assert_eq!((view.header().min_t_ns, view.header().max_t_ns), (-11, 29));
    assert!(SegmentView::open(PADDED).is_ok());
}
