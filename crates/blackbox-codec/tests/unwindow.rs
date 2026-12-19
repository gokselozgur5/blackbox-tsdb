use blackbox_codec::{StorageError, UnwindowError, XorDecoder, XorEncoder};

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

#[test]
fn rejects_reuse_before_a_window_is_defined() {
    let bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0x80];
    let mut decoder = XorDecoder::new(&bytes, 66).unwrap();
    assert_eq!(decoder.next_bits().unwrap(), Some(0));
    for _ in 0..2 {
        assert_eq!(decoder.next_bits(), Err(UnwindowError::MissingWindow));
    }
}

#[test]
fn rejects_windows_that_extend_past_the_value() {
    for (header, leading, width) in [([0xc2, 0], 1, 64), ([0xc5, 0xf8], 2, 63)] {
        let mut bytes = [0; 10];
        bytes[8..].copy_from_slice(&header);
        let mut decoder = XorDecoder::new(&bytes, 77).unwrap();
        assert_eq!(decoder.next_bits().unwrap(), Some(0));
        for _ in 0..2 {
            assert_eq!(
                decoder.next_bits(),
                Err(UnwindowError::InvalidWindow { leading, width })
            );
        }
    }
}

#[test]
fn rejects_truncation_without_consuming_the_record() {
    let bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0xc4, 0x16, 0x90];
    for (valid_bits, prefix, offset, len) in [
        (63, 0, 0, 64),
        (65, 1, 65, 1),
        (76, 1, 71, 6),
        (78, 1, 77, 2),
        (83, 3, 82, 2),
    ] {
        let mut decoder = XorDecoder::new(&bytes, valid_bits).unwrap();
        for bits in [0, 3 << 60, 3 << 60].into_iter().take(prefix) {
            assert_eq!(decoder.next_bits().unwrap(), Some(bits));
        }
        for _ in 0..2 {
            assert_eq!(
                decoder.next_bits(),
                Err(UnwindowError::Read(StorageError::BoundsViolation {
                    offset,
                    len
                }))
            );
        }
    }
}

#[test]
fn interoperates_with_the_writer_for_raw_binary64_values() {
    let samples = [
        0.0f64.to_bits(),
        (-0.0f64).to_bits(),
        1,
        f64::INFINITY.to_bits(),
        f64::NEG_INFINITY.to_bits(),
        0x7ff8_0000_0000_0001,
        0x7ff8_0000_0000_0001,
        0x7ff0_0000_0000_0002,
        0,
    ];
    let mut encoder = XorEncoder::default();
    for bits in samples {
        encoder.push(bits).unwrap();
    }
    let valid_bits = encoder.bit_len();
    assert_decoding(&encoder.finish(), valid_bits, &samples);
}

#[test]
fn respects_an_empty_logical_stream_and_rejects_excess_bits() {
    assert_decoding(&[0xff], 0, &[]);
    assert_eq!(
        XorDecoder::new(&[0xff], 9).unwrap_err(),
        StorageError::BoundsViolation { offset: 0, len: 9 }
    );
}
