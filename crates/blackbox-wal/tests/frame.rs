use blackbox_wal::{decode_sample, encode_sample, Sample, SeriesId};

const FRAME_A: [u8; 26] = [
    0x78, 0x00, 0x67, 0x9b, 0x08, 0x00, 0x07, 0x00, 0x00, 0x00, 0x2a, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80,
];
const FRAME_B: [u8; 26] = [
    0xad, 0xae, 0xe3, 0x5c, 0x08, 0x00, 0x07, 0x00, 0x00, 0x00, 0x2b, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xf8, 0x3f,
];

#[test]
fn sample_fixtures_match_and_decode_one_record_at_a_time() {
    let bytes = [FRAME_A, FRAME_B].concat();
    let mut cursor = 0;
    for (fixture, t_ns, value) in [(FRAME_A, 42, -0.0_f64), (FRAME_B, 43, 1.5)] {
        let offset = 16 + cursor as u64;
        let sample = Sample { t_ns, value };
        assert_eq!(encode_sample(SeriesId(7), sample, offset).unwrap(), fixture);
        let (series, decoded, consumed) = decode_sample(&bytes[cursor..], offset).unwrap();
        assert_eq!(series, SeriesId(7));
        assert_eq!(decoded.t_ns, t_ns);
        assert_eq!(decoded.value.to_bits(), value.to_bits());
        assert_eq!(consumed, 26);
        cursor += consumed;
    }
    assert_eq!(cursor, bytes.len());
}

#[test]
fn sample_round_trip_preserves_distinct_nan_bits() {
    for bits in [0x7ff8_0000_0000_0001, 0x7ff0_0000_0000_0002] {
        let sample = Sample {
            t_ns: -1,
            value: f64::from_bits(bits),
        };
        let bytes = encode_sample(SeriesId(7), sample, 16).unwrap();
        let (_, decoded, _) = decode_sample(&bytes, 16).unwrap();
        assert_eq!(decoded.value.to_bits(), bits);
    }
}
