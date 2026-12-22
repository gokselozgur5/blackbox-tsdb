use blackbox_codec::{StorageError, UnwindowError, XorDecoder};

#[test]
fn skips_replacement_and_reuse() {
    // Raw zero, one-bit window, two-bit replacement, then two reuses.
    let bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0x0f, 0x00, 0x5d, 0x48];
    let mut full = XorDecoder::new(&bytes, 101).unwrap();
    let mut skipping = XorDecoder::new(&bytes, 101).unwrap();
    for expected in [0, 1 << 63, 1 << 62, 3 << 62] {
        assert_eq!(full.next_bits(), Ok(Some(expected)));
        assert_eq!(skipping.skip_value(), Ok(true));
    }
    assert_eq!(full.next_bits(), Ok(Some(1 << 63)));
    assert_eq!(skipping.next_bits(), Ok(Some(1 << 63)));
    assert_eq!(skipping.skip_value(), Ok(false));
}

#[test]
fn skips_repeated_nan_and_rejects_short_final_window() {
    let nan = 0x7ff8_0000_0000_0123;
    // Quiet NaN, two repeats, then a fresh one-bit sign window.
    let bytes = [0x7f, 0xf8, 0, 0, 0, 0, 0x01, 0x23, 0x30, 0x03];
    for valid_bits in [79, 80] {
        let mut decoder = XorDecoder::new(&bytes, valid_bits).unwrap();
        for _ in 0..3 {
            assert_eq!(decoder.skip_value(), Ok(true));
        }
        if valid_bits == 79 {
            let error =
                || UnwindowError::Read(StorageError::BoundsViolation { offset: 79, len: 1 });
            assert_eq!(decoder.skip_value(), Err(error()));
            assert_eq!(decoder.next_bits(), Err(error()));
        } else {
            assert_eq!(decoder.next_bits(), Ok(Some(nan | (1 << 63))));
            assert_eq!(decoder.skip_value(), Ok(false));
        }
    }
}
