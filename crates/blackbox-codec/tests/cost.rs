use blackbox_codec::{DeltaEncoder, DeltaError};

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
