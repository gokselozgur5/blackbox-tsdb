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
