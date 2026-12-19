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
