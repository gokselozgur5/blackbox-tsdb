use blackbox_codec::{BitReader, SliceBitReader, StorageError};

#[test]
fn peeks_across_a_byte_boundary_without_consuming() {
    let mut reader = SliceBitReader::new(&[0xb2, 0x6f], 13).unwrap();
    assert_eq!(reader.read_bits(3), Ok(0b101));

    assert_eq!(reader.peek_bits(7), Ok(0b1001001));
    assert_eq!(reader.position(), 3);
    assert_eq!(reader.remaining_bits(), 10);
    assert_eq!(reader.read_bits(7), Ok(0b1001001));
    assert_eq!(reader.read_bits(3), Ok(0b101));
    assert_eq!(reader.peek_bits(0), Ok(0));
    assert_eq!(reader.position(), 13);
}

#[test]
fn rejected_peeks_preserve_position_and_remaining_bits() {
    let mut reader = SliceBitReader::new(&[0xff; 9], 72).unwrap();
    assert_eq!(reader.read_bits(7), Ok(0x7f));

    assert_eq!(reader.peek_bits(64), Ok(u64::MAX));
    for width in [65, 66] {
        assert_eq!(
            reader.peek_bits(width),
            Err(StorageError::BoundsViolation {
                offset: 7,
                len: usize::from(width),
            })
        );
        assert_eq!(reader.position(), 7);
        assert_eq!(reader.remaining_bits(), 65);
    }

    assert_eq!(reader.read_bits(64), Ok(u64::MAX));

    let mut reader = SliceBitReader::new(&[0xb2, 0x6f], 13).unwrap();
    assert_eq!(reader.read_bits(10), Ok(0b1011001001));
    assert_eq!(
        reader.peek_bits(4),
        Err(StorageError::BoundsViolation { offset: 10, len: 4 })
    );
    assert_eq!(reader.position(), 10);
    assert_eq!(reader.remaining_bits(), 3);
    assert_eq!(reader.read_bits(3), Ok(0b101));
}
