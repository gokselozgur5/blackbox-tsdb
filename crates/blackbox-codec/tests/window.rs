use blackbox_codec::XorEncoder;

fn assert_encoding(samples: &[(u64, usize)], expected: &[u8]) {
    let mut encoder = XorEncoder::default();
    for &(bits, bit_len) in samples {
        encoder.push(bits).unwrap();
        assert_eq!(encoder.bit_len(), bit_len);
    }
    assert_eq!(encoder.finish(), expected);
}

#[test]
fn encodes_first_repeat_reuse_and_wider_window() {
    assert_encoding(
        &[
            (0x3ff0_0000_0000_0000, 64),
            (0x0ff0_0000_0000_0000, 79),
            (0x0ff0_0000_0000_0000, 80),
            (0x1ff0_0000_0000_0000, 84),
            (0x3ff0_0000_0000_0000, 88),
            (0xb7f0_0000_0000_0000, 106),
        ],
        // Raw value, 11 00010 000010 11, 0, 10 01, 10 10, 11 00000 000101 10001.
        &[
            0x3f, 0xf0, 0, 0, 0, 0, 0, 0, 0xc4, 0x16, 0x9a, 0xc0, 0x2c, 0x40,
        ],
    );
}

#[test]
fn preserves_zero_sign_and_lowest_mantissa_bit() {
    assert_encoding(
        &[(0, 64), (1 << 63, 78), ((1 << 63) | 1, 124)],
        &[
            0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0x0f, 0xfc, 0x20, 0, 0, 0, 0x10,
        ],
    );
}

#[test]
fn clamps_leading_zeros_and_reuses_the_encoded_window() {
    assert_encoding(
        &[
            (0, 64),
            (1 << 32, 78),
            ((1 << 32) | (1 << 31), 93),
            (1 << 31, 97),
        ],
        &[0, 0, 0, 0, 0, 0, 0, 0, 0xfe, 0x0f, 0xf8, 0x4d, 0],
    );
}

#[test]
fn encodes_full_width_as_zero() {
    assert_encoding(
        &[(0, 64), ((1 << 63) | 1, 141)],
        &[
            0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0x04, 0, 0, 0, 0, 0, 0, 0, 0x08,
        ],
    );
}

#[test]
fn distinguishes_nan_payloads_from_identical_repetitions() {
    assert_encoding(
        &[
            (0x7ff8_0000_0000_0001, 64),
            (0x7ff8_0000_0000_0001, 65),
            (0x7ff8_0000_0000_0000, 111),
        ],
        &[0x7f, 0xf8, 0, 0, 0, 0, 0, 1, 0x7f, 0x84, 0, 0, 0, 0x02],
    );
}

#[test]
fn empty_encoder_has_no_bits_or_bytes() {
    let encoder = XorEncoder::default();
    assert_eq!(encoder.bit_len(), 0);
    assert!(encoder.finish().is_empty());
}
