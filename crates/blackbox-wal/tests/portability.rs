use blackbox_wal::{
    crc32c, decode_sample, encode_sample, Sample, SeriesId, StorageError, WAL_HEADER_LEN,
};

// Archived FRAME_A from walv1.rs, independent of the current encoder.
const ARCHIVED: [u8; 26] = [
    0x78, 0x00, 0x67, 0x9b, 0x08, 0x00, 0x07, 0x00, 0x00, 0x00, 0x2a, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80,
];
const OFFSET: u64 = WAL_HEADER_LEN as u64;

#[test]
fn archived_record_has_the_same_representation_on_every_target() {
    let (series, sample, consumed) = decode_sample(&ARCHIVED, OFFSET).unwrap();
    assert_eq!(series, SeriesId(7));
    assert_eq!(sample.t_ns, 42);
    assert_eq!(sample.value.to_bits(), (-0.0_f64).to_bits());
    assert_eq!(consumed, ARCHIVED.len());

    let encoded = encode_sample(
        SeriesId(7),
        Sample {
            t_ns: 42,
            value: -0.0,
        },
        OFFSET,
    )
    .unwrap();
    assert_eq!(encoded, ARCHIVED);
    if let Some(path) = std::env::var_os("BLACKBOX_WAL_PORTABILITY_OUTPUT") {
        std::fs::write(path, encoded).unwrap();
    }
}

#[test]
fn rejects_a_record_with_a_native_width_length_field() {
    let mut wide = ARCHIVED.to_vec();
    for width in [4, 8] {
        wide.resize(ARCHIVED.len() + width - 2, 0);
        wide[4 + width..].copy_from_slice(&ARCHIVED[6..]);
        wide[6..4 + width].fill(0);
        let crc = crc32c(&wide[4..]).to_le_bytes();
        wide[..4].copy_from_slice(&crc);

        assert!(matches!(
            decode_sample(&wide, OFFSET),
            Err(StorageError::CorruptFrame { offset: OFFSET, .. })
        ));
    }
}
