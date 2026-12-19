use blackbox_codec::{DeltaDecoder, StorageError, UndeltaError};

#[test]
fn decreasing_timestamp_leaves_record_unconsumed() {
    let bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0x9f, 0];
    let mut decoder = DeltaDecoder::new(&bytes, 73).unwrap();
    assert_eq!(decoder.next_timestamp(), Ok(Some(0)));
    for _ in 0..2 {
        assert_eq!(
            decoder.next_timestamp(),
            Err(UndeltaError::OutOfOrderTimestamp)
        );
    }
}

#[test]
fn decodes_negative_epoch_and_irregular_steps_followed_by_equal_deltas() {
    let bytes = [
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x9c, 0xa2, 0x6a, 0x2f, 0x49, 0x5f, 0x80, 0, 0,
        0, 0, 0, 0x05, 0xdc, 0, 0, 0,
    ];
    let mut decoder = DeltaDecoder::new(&bytes, 185).unwrap();
    for timestamp in [-100, -95, -20, 355, 3730]
        .into_iter()
        .chain((1..=16).map(|step| 3730 + step * 3375))
    {
        assert_eq!(decoder.next_timestamp(), Ok(Some(timestamp)));
    }
    assert_eq!(decoder.next_timestamp(), Ok(None));
    assert_eq!(decoder.next_timestamp(), Ok(None));
}

#[test]
fn decodes_empty_block() {
    let mut decoder = DeltaDecoder::new(&[0xff], 0).unwrap();
    assert_eq!(decoder.next_timestamp(), Ok(None));
}

#[test]
fn rejects_truncated_initial_timestamp_prefix_and_escape() {
    let bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0xf0, 0, 0, 0, 0, 0, 0, 0, 0];
    for (valid_bits, offset, len) in [(63, 0, 64), (67, 67, 1), (131, 68, 64)] {
        let mut decoder = DeltaDecoder::new(&bytes, valid_bits).unwrap();
        if valid_bits >= 64 {
            assert_eq!(decoder.next_timestamp(), Ok(Some(0)));
        }
        for _ in 0..2 {
            assert_eq!(
                decoder.next_timestamp(),
                Err(UndeltaError::Read(StorageError::BoundsViolation {
                    offset,
                    len
                }))
            );
        }
    }
}

#[test]
fn rejects_timestamp_overflow_at_both_limits() {
    let upper = [0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xa0, 0];
    let lower = [0x80, 0, 0, 0, 0, 0, 0, 0, 0x9f, 0];
    for (bytes, start) in [(upper, i64::MAX), (lower, i64::MIN)] {
        let mut decoder = DeltaDecoder::new(&bytes, 73).unwrap();
        assert_eq!(decoder.next_timestamp(), Ok(Some(start)));
        for _ in 0..2 {
            assert_eq!(
                decoder.next_timestamp(),
                Err(UndeltaError::ArithmeticOverflow)
            );
        }
    }
}

#[test]
fn rejects_delta_overflow_even_if_timestamp_would_fit() {
    let bytes = [
        0x80, 0, 0, 0, 0, 0, 0, 0, 0xf7, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfa, 0,
    ];
    let mut decoder = DeltaDecoder::new(&bytes, 141).unwrap();
    assert_eq!(decoder.next_timestamp(), Ok(Some(i64::MIN)));
    assert_eq!(decoder.next_timestamp(), Ok(Some(-1)));
    for _ in 0..2 {
        assert_eq!(
            decoder.next_timestamp(),
            Err(UndeltaError::ArithmeticOverflow)
        );
    }
}
