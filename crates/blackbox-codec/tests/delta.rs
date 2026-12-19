use blackbox_codec::{BitReader, DeltaEncoder, DeltaError, SliceBitReader, StorageError};

fn append_expected(bytes: &mut Vec<u8>, record: u128, width: u32) {
    let padded = (record << (128 - width)).to_be_bytes();
    bytes.extend_from_slice(&padded[..width.div_ceil(8) as usize]);
}

#[test]
fn encodes_both_sides_of_every_signed_tier_boundary() {
    let cases = [
        (-2048, 0xf_ffff_ffff_ffff_f800, 68),
        (-2047, 0xe000, 16),
        (-256, 0xe6ff, 16),
        (-255, 0xc00, 12),
        (-64, 0xcbf, 12),
        (-63, 0x100, 9),
        (-1, 0x13e, 9),
        (0, 0, 1),
        (1, 0x140, 9),
        (64, 0x17f, 9),
        (65, 0xd40, 12),
        (256, 0xdff, 12),
        (257, 0xe900, 16),
        (2048, 0xefff, 16),
        (2049, 0xf_0000_0000_0000_0801, 68),
    ];

    for (change, record, width) in cases {
        let mut encoder = DeltaEncoder::default();
        encoder.push(0).unwrap();
        encoder.push(2048).unwrap();
        encoder.push(4096 + change).unwrap();

        let mut expected = vec![0; 8];
        expected.extend_from_slice(&[0xef, 0xff]);
        append_expected(&mut expected, record, width);
        assert_eq!(encoder.finish(), expected, "change {change}");
    }
}

#[test]
fn rejects_invalid_timestamps_without_changing_bytes_or_state() {
    for (invalid, expected_error) in [
        (i64::MIN, DeltaError::OutOfOrderTimestamp),
        (i64::MAX, DeltaError::ArithmeticOverflow),
    ] {
        for continuation in [None, Some(i64::MIN + 2)] {
            let mut encoder = DeltaEncoder::default();
            encoder.push(i64::MIN).unwrap();
            encoder.push(i64::MIN + 1).unwrap();
            assert_eq!(encoder.push(invalid).as_ref(), Err(&expected_error));

            let mut expected = i64::MIN.to_be_bytes().to_vec();
            expected.extend_from_slice(&[0xa0, 0x00]);
            if let Some(timestamp) = continuation {
                for next in timestamp..timestamp + 8 {
                    encoder.push(next).unwrap();
                }
                expected.push(0);
            }
            assert_eq!(encoder.finish(), expected, "{expected_error}");
        }
    }
}

#[test]
fn encodes_extreme_deltas_and_equal_timestamps() {
    let mut encoder = DeltaEncoder::default();
    for timestamp in [i64::MIN, -1, -1] {
        encoder.push(timestamp).unwrap();
    }

    let mut expected = i64::MIN.to_be_bytes().to_vec();
    expected.extend_from_slice(&[
        0xf7, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x01,
    ]);
    assert_eq!(encoder.finish(), expected);
}

#[test]
fn finishes_empty_and_single_timestamp_streams() {
    assert!(DeltaEncoder::default().finish().is_empty());

    let mut encoder = DeltaEncoder::default();
    encoder.push(i64::MAX).unwrap();
    assert_eq!(encoder.finish(), i64::MAX.to_be_bytes());
}

#[test]
fn reports_exact_bit_length_for_the_reader() {
    let mut encoder = DeltaEncoder::default();
    assert_eq!(encoder.bit_len(), 0);

    encoder.push(42).unwrap();
    assert_eq!(encoder.bit_len(), 64);
    for expected_len in 65..=67 {
        encoder.push(42).unwrap();
        assert_eq!(encoder.bit_len(), expected_len);
    }
    assert_eq!(encoder.push(41), Err(DeltaError::OutOfOrderTimestamp));
    let bit_len = encoder.bit_len();
    assert_eq!(bit_len, 67);

    let bytes = encoder.finish();
    let mut reader = SliceBitReader::new(&bytes, bit_len).unwrap();
    assert_eq!(reader.read_bits(64), Ok(42));
    assert_eq!(reader.read_bits(3), Ok(0));
    assert_eq!(
        reader.read_bit(),
        Err(StorageError::BoundsViolation { offset: 67, len: 1 })
    );
}
