use blackbox_codec::{DeltaDecoder, DeltaEncoder, DeltaError, UndeltaError};

fn expected_from_steps(start: i64, steps: &[i64]) -> Vec<i64> {
    let mut timestamps = vec![start];
    for &step in steps {
        let next = i128::from(*timestamps.last().expect("start")) + i128::from(step);
        timestamps.push(i64::try_from(next).expect("tiny step stays in i64"));
    }
    timestamps
}

fn round_trip(timestamps: &[i64]) -> Vec<i64> {
    let mut encoder = DeltaEncoder::default();
    for &timestamp in timestamps {
        encoder.push(timestamp).expect("legal interval");
    }
    let valid_bits = encoder.bit_len();
    let bytes = encoder.finish();
    let mut decoder = DeltaDecoder::new(&bytes, valid_bits).expect("decoder");
    let mut decoded = Vec::new();
    while let Some(timestamp) = decoder.next_timestamp().expect("decode") {
        decoded.push(timestamp);
    }
    decoded
}

fn retain_smallest(timestamps: &[i64]) {
    if round_trip(timestamps) == timestamps {
        return;
    }
    for end in 1..=timestamps.len() {
        let prefix = &timestamps[..end];
        let decoded = round_trip(prefix);
        if decoded != prefix {
            panic!("smallest mismatch at {end}: {decoded:?} != {prefix:?}");
        }
    }
}

#[test]
fn tiny_positive_deltas_near_i64_min_match_widened_arithmetic() {
    let expected = expected_from_steps(i64::MIN, &[1, 1, 2, 1, 3, 1, 1]);
    retain_smallest(&expected);
    let mut previous = expected[0];
    let mut previous_delta = 0i64;
    for &timestamp in &expected[1..] {
        let delta = i64::try_from(i128::from(timestamp) - i128::from(previous)).unwrap();
        i64::try_from(i128::from(delta) - i128::from(previous_delta)).unwrap();
        previous = timestamp;
        previous_delta = delta;
    }
    assert_eq!(round_trip(&expected), expected);
}

#[test]
fn tiny_positive_deltas_near_i64_max_match_widened_arithmetic() {
    let expected = expected_from_steps(i64::MAX - 7, &[1, 1, 1, 1, 1, 1, 1]);
    retain_smallest(&expected);
    assert_eq!(expected.last().copied(), Some(i64::MAX));
    let mut previous = expected[0];
    let mut previous_delta = 0i64;
    for &timestamp in &expected[1..] {
        let delta = i64::try_from(i128::from(timestamp) - i128::from(previous)).unwrap();
        i64::try_from(i128::from(delta) - i128::from(previous_delta)).unwrap();
        previous = timestamp;
        previous_delta = delta;
    }
    assert_eq!(round_trip(&expected), expected);
}

#[test]
fn tiny_positive_deltas_span_the_signed_epoch() {
    let expected = expected_from_steps(-3, &[1, 1, 1, 1, 1, 1]);
    retain_smallest(&expected);
    assert!(expected.iter().any(|&timestamp| timestamp < 0));
    assert!(expected.contains(&0));
    assert!(expected.iter().any(|&timestamp| timestamp > 0));
    assert_eq!(round_trip(&expected), expected);
}

#[test]
fn encoder_keeps_state_when_delta_overflows_a_representable_time() {
    assert!(i64::try_from(i128::from(i64::MAX) - i128::from(i64::MIN)).is_err());
    let mut encoder = DeltaEncoder::default();
    encoder.push(i64::MIN).unwrap();
    assert_eq!(encoder.push(i64::MAX), Err(DeltaError::ArithmeticOverflow));
    encoder.push(-1).unwrap();
    let valid_bits = encoder.bit_len();
    let bytes = encoder.finish();
    let mut decoder = DeltaDecoder::new(&bytes, valid_bits).unwrap();
    assert_eq!(decoder.next_timestamp(), Ok(Some(i64::MIN)));
    assert_eq!(decoder.next_timestamp(), Ok(Some(-1)));
    assert_eq!(decoder.next_timestamp(), Ok(None));
}

fn append_msb(bytes: &mut Vec<u8>, bit_len: &mut usize, value: u64, width: u8) {
    for offset in (0..width).rev() {
        if *bit_len % 8 == 0 {
            bytes.push(0);
        }
        if (value >> offset) & 1 == 1 {
            bytes[*bit_len / 8] |= 1 << (7 - *bit_len % 8);
        }
        *bit_len += 1;
    }
}

#[test]
fn decoder_keeps_state_when_delta_overflows_a_representable_time() {
    let mut encoder = DeltaEncoder::default();
    encoder.push(i64::MIN).unwrap();
    encoder.push(-1).unwrap();
    let mut bit_len = encoder.bit_len();
    let mut bytes = encoder.finish();
    append_msb(&mut bytes, &mut bit_len, 0b10, 2);
    append_msb(&mut bytes, &mut bit_len, 64, 7);

    let widened_delta = i128::from(i64::MAX) + 1;
    assert!(i64::try_from(widened_delta).is_err());
    assert_eq!(i64::try_from(i128::from(-1) + widened_delta), Ok(i64::MAX));

    let mut decoder = DeltaDecoder::new(&bytes, bit_len).unwrap();
    assert_eq!(decoder.next_timestamp(), Ok(Some(i64::MIN)));
    assert_eq!(decoder.next_timestamp(), Ok(Some(-1)));
    for _ in 0..2 {
        assert_eq!(
            decoder.next_timestamp(),
            Err(UndeltaError::ArithmeticOverflow)
        );
    }
}

#[test]
fn decoder_rejects_unrepresentable_time_with_a_representable_delta() {
    let mut encoder = DeltaEncoder::default();
    encoder.push(i64::MAX).unwrap();
    let mut bit_len = encoder.bit_len();
    let mut bytes = encoder.finish();
    append_msb(&mut bytes, &mut bit_len, 0b10, 2);
    append_msb(&mut bytes, &mut bit_len, 64, 7);

    assert_eq!(i64::try_from(1i128), Ok(1));
    assert!(i64::try_from(i128::from(i64::MAX) + 1).is_err());

    let mut decoder = DeltaDecoder::new(&bytes, bit_len).unwrap();
    assert_eq!(decoder.next_timestamp(), Ok(Some(i64::MAX)));
    for _ in 0..2 {
        assert_eq!(
            decoder.next_timestamp(),
            Err(UndeltaError::ArithmeticOverflow)
        );
    }
}
