use blackbox_codec::{BitReader, BitWriter, SliceBitReader, StorageError, VecBitWriter};

#[test]
fn reads_unaligned_fields_and_stops_before_padding() {
    // Fields: 101, 1001001, 101. The remaining three bits are padding.
    let mut reader = SliceBitReader::new(&[0xb2, 0x6f], 13).unwrap();

    assert_eq!(reader.read_bits(3), Ok(0b101));
    assert_eq!(reader.read_bits(7), Ok(0b1001001));
    assert_eq!(reader.read_bits(3), Ok(0b101));
    assert_eq!(reader.position(), 13);
    assert_eq!(reader.read_bits(0), Ok(0));
    assert_eq!(
        reader.read_bit(),
        Err(StorageError::BoundsViolation { offset: 13, len: 1 })
    );
    assert_eq!(reader.position(), 13);
}

#[test]
fn rejects_oversized_and_truncated_fields_without_advancing() {
    let mut reader = SliceBitReader::new(&[0xb2, 0x6f], 13).unwrap();
    assert_eq!(reader.read_bits(10), Ok(0b1011001001));

    for width in [65, 4] {
        assert_eq!(
            reader.read_bits(width),
            Err(StorageError::BoundsViolation {
                offset: 10,
                len: usize::from(width),
            })
        );
        assert_eq!(reader.position(), 10);
    }

    assert_eq!(reader.read_bits(3), Ok(0b101));
}

#[test]
fn validates_bit_limits_and_accepts_empty_streams() {
    for len in [9, usize::MAX] {
        assert_eq!(
            SliceBitReader::new(&[0xff], len).unwrap_err(),
            StorageError::BoundsViolation { offset: 0, len }
        );
    }

    let mut reader = SliceBitReader::new(&[], 0).unwrap();
    assert_eq!(reader.read_bits(0), Ok(0));
    assert_eq!(
        reader.read_bit(),
        Err(StorageError::BoundsViolation { offset: 0, len: 1 })
    );
}

#[test]
fn reads_an_unaligned_full_width_field_from_the_writer() {
    let value = 0xfedc_ba98_7654_3210;
    let mut writer = VecBitWriter::default();
    writer.write_bit(true);
    writer.write_bits(value, 64);
    writer.write_bit(false);
    let bytes = writer.finish();

    let mut reader = SliceBitReader::new(&bytes, 66).unwrap();
    assert_eq!(reader.read_bit(), Ok(true));
    assert_eq!(reader.read_bits(64), Ok(value));
    assert_eq!(reader.read_bit(), Ok(false));
    assert_eq!(reader.position(), 66);
}
