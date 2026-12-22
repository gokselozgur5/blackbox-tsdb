use blackbox_codec::{decode_chunks, DeltaEncoder, XorEncoder};

type Column = (Vec<u8>, usize);

fn encode_block(samples: &[(i64, u64)]) -> (Column, Column) {
    let mut timestamps = DeltaEncoder::default();
    let mut values = XorEncoder::default();
    for &(timestamp, bits) in samples {
        timestamps.push(timestamp).unwrap();
        values.push(bits).unwrap();
    }
    let timestamp_bits = timestamps.bit_len();
    let value_bits = values.bit_len();
    (
        (timestamps.finish(), timestamp_bits),
        (values.finish(), value_bits),
    )
}

#[test]
fn fresh_blocks_reset_timestamp_and_xor_predictors() {
    let suffix = [(10, 0), (11, (-0.0_f64).to_bits())];
    let mut timestamps = Vec::new();
    let mut values = Vec::new();
    let mut check_decode = |time: &Column, value: &Column, samples: [(i64, u64); 2]| {
        decode_chunks(
            &time.0,
            time.1,
            &value.0,
            value.1,
            &mut timestamps,
            &mut values,
        )
        .unwrap();
        assert_eq!(timestamps, samples.map(|sample| sample.0));
        assert_eq!(values, samples.map(|sample| sample.1));
    };
    // The prefixes end with different deltas and narrow versus full XOR windows.
    for prefix in [[(0, 1), (2, 0)], [(-100, u64::MAX), (-20, 0)]] {
        let (time, value) = encode_block(&prefix);
        check_decode(&time, &value, prefix);

        let (time, value) = encode_block(&suffix);
        // Raw first timestamp, then tag 10 with the seven-bit biased delta 64.
        assert_eq!(time, (vec![0, 0, 0, 0, 0, 0, 0, 10, 0xa0, 0], 73));
        // Raw +0.0, then a fresh one-bit XOR window at the sign bit.
        assert_eq!(value, (vec![0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0x0c], 78));
        check_decode(&time, &value, suffix);
    }
}
