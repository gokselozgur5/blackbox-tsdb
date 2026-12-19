use blackbox_codec::XorDecoder;

fn assert_decoding(bytes: &[u8], valid_bits: usize, expected: &[u64]) {
    let mut decoder = XorDecoder::new(bytes, valid_bits).unwrap();
    for &bits in expected {
        assert_eq!(decoder.next_bits().unwrap(), Some(bits));
    }
    assert_eq!(decoder.next_bits().unwrap(), None);
}

#[test]
fn decodes_fresh_repeated_and_reused_windows() {
    // Raw value, 11 00010 000010 11, 0, 10 01, 10 10, 11 00000 000101 10001.
    let bytes = [
        0x3f, 0xf0, 0, 0, 0, 0, 0, 0, 0xc4, 0x16, 0x9a, 0xc0, 0x2c, 0x40,
    ];
    assert_decoding(
        &bytes,
        106,
        &[
            0x3ff0_0000_0000_0000,
            0x0ff0_0000_0000_0000,
            0x0ff0_0000_0000_0000,
            0x1ff0_0000_0000_0000,
            0x3ff0_0000_0000_0000,
            0xb7f0_0000_0000_0000,
        ],
    );
}

#[test]
fn decodes_sign_and_least_significant_bit_changes() {
    // Raw zero, 11 00000 000001 1, 11 11111 100001 followed by a 33-bit one.
    let bytes = [
        0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0x0f, 0xfc, 0x20, 0, 0, 0, 0x10,
    ];
    assert_decoding(&bytes, 124, &[0, 1 << 63, (1 << 63) | 1]);
}

#[test]
fn decodes_full_width_payload() {
    // Raw zero, 11 00000 000000 followed by a payload with both ends set.
    let bytes = [
        0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0x04, 0, 0, 0, 0, 0, 0, 0, 0x08,
    ];
    assert_decoding(&bytes, 141, &[0, (1 << 63) | 1]);
}
