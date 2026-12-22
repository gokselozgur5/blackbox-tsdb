use blackbox_codec::{DeltaEncoder, DeltaError, XorEncoder};

#[test]
fn timestamp_cost_matches_each_tier_without_advancing_history() {
    let mut encoder = DeltaEncoder::default();
    for (timestamp, expected) in [(0, 64), (0, 1), (64, 9), (384, 12), (2752, 16), (7169, 68)] {
        let before = encoder.bit_len();
        for _ in 0..2 {
            encoder.next_bit_len(timestamp + 1).unwrap();
            assert_eq!(encoder.next_bit_len(timestamp).unwrap(), expected);
        }
        assert_eq!(encoder.bit_len(), before);
        encoder.push(timestamp).unwrap();
        assert_eq!(encoder.bit_len() - before, expected);
    }
}

#[test]
fn timestamp_cost_reports_timestamp_errors() {
    let mut encoder = DeltaEncoder::default();
    encoder.push(i64::MIN + 1).unwrap();
    assert_eq!(
        encoder.next_bit_len(i64::MIN),
        Err(DeltaError::OutOfOrderTimestamp)
    );
    assert_eq!(
        encoder.next_bit_len(i64::MAX),
        Err(DeltaError::ArithmeticOverflow)
    );
    encoder.push(i64::MIN + 1).unwrap();
    assert_eq!(encoder.bit_len(), 65);
}

#[test]
fn xor_cost_matches_each_encoding_without_advancing_history() {
    let mut encoder = XorEncoder::default();
    for (bits, expected) in [
        (0, 64),
        (0x30_0000_0000, 15),
        (0x10_0000_0000, 4),
        (0x10_0000_0000, 1),
        (0, 4),
        (u64::MAX, 77),
    ] {
        let before = encoder.bit_len();
        for _ in 0..2 {
            encoder.next_bit_len(!bits);
            assert_eq!(encoder.next_bit_len(bits), expected);
        }
        assert_eq!(encoder.bit_len(), before);
        encoder.push(bits).unwrap();
        assert_eq!(encoder.bit_len() - before, expected);
    }
}
