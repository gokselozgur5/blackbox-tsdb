use blackbox_codec::{DeltaDecoder, DeltaEncoder, StorageError, UndeltaError};

#[test]
fn skips_across_delta_widths_and_preserves_the_suffix() {
    let timestamps = [-100, -95, -20, 355, 3730, 7105, 10480];
    let mut encoder = DeltaEncoder::default();
    for timestamp in timestamps {
        encoder.push(timestamp).unwrap();
    }
    let valid_bits = encoder.bit_len();
    let bytes = encoder.finish();

    for skipped in 0..=timestamps.len() {
        let mut decoder = DeltaDecoder::new(&bytes, valid_bits).unwrap();
        assert_eq!(decoder.skip_timestamps(skipped), Ok(skipped));
        for &timestamp in &timestamps[skipped..] {
            assert_eq!(decoder.next_timestamp(), Ok(Some(timestamp)));
        }
        assert_eq!(decoder.skip_timestamps(1), Ok(0));
    }
    let mut decoder = DeltaDecoder::new(&bytes, valid_bits).unwrap();
    assert_eq!(decoder.skip_timestamps(usize::MAX), Ok(timestamps.len()));
    assert_eq!(decoder.next_timestamp(), Ok(None));
}

#[test]
fn truncated_skipped_field_remains_unconsumed() {
    let mut encoder = DeltaEncoder::default();
    for timestamp in [10, 15, 85] {
        encoder.push(timestamp).unwrap();
    }
    let valid_bits = encoder.bit_len() - 1;
    let bytes = encoder.finish();
    let mut decoder = DeltaDecoder::new(&bytes, valid_bits).unwrap();
    let truncated = || UndeltaError::Read(StorageError::BoundsViolation { offset: 76, len: 9 });

    assert_eq!(decoder.skip_timestamps(3), Err(truncated()));
    assert_eq!(decoder.next_timestamp(), Err(truncated()));
    assert_eq!(decoder.skip_timestamps(1), Err(truncated()));
}
