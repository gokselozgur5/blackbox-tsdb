use blackbox_codec::{DeltaDecoder, UndeltaError};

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
