use blackbox_wal::{Sample, SeriesId, StorageError};

#[test]
fn sample_preserves_negative_timestamp_and_zero_bits() {
    let sample = Sample {
        t_ns: -123,
        value: -0.0,
    };

    assert_eq!(sample.t_ns, -123);
    assert_eq!(sample.value.to_bits(), 0x8000_0000_0000_0000);
}

#[test]
fn bounds_violation_preserves_offset_and_length() {
    let error = StorageError::BoundsViolation {
        offset: 1_u64 << 32,
        len: 8,
    };
    let StorageError::BoundsViolation { offset, len } = error else {
        panic!("expected a bounds violation");
    };
    assert_eq!((offset, len), (4_294_967_296, 8));
}

#[test]
fn series_ids_order_numerically() {
    assert!(SeriesId(7) < SeriesId(10));
}
