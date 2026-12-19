use blackbox_codec::{BitWriter, VecBitWriter, WriteError};

#[test]
fn packs_mixed_widths_in_stream_order() {
    let mut writer = VecBitWriter::default();
    writer.write_bits(0b1101, 3);
    writer.write_bits(u64::MAX, 0);
    writer.write_bits(0x8000_0000_0000_0001, 64);
    writer.write_bits(0b10011, 5);

    assert_eq!(writer.finish(), [0xb0, 0, 0, 0, 0, 0, 0, 0, 0x33],);
}

#[test]
fn finishes_empty_and_zero_pads_partial_bytes() {
    assert!(VecBitWriter::default().finish().is_empty());

    let mut writer = VecBitWriter::default();
    writer.write_bit(true);
    writer.write_bit(false);
    writer.write_bit(true);
    assert_eq!(writer.finish(), [0xa0]);
}

#[test]
fn rejects_cross_byte_write_without_changing_bytes_or_cursor() {
    let mut retry = VecBitWriter::default();
    let mut finish_after_error = VecBitWriter::default();
    for writer in [&mut retry, &mut finish_after_error] {
        writer.write_bits(0b101_0101, 7);
        assert_eq!(
            writer.try_write_bits(0x3ff, 10, 2),
            Err(WriteError::InsufficientCapacity)
        );
    }

    assert_eq!(finish_after_error.finish(), [0xaa]);
    assert_eq!(retry.try_write_bits(0x101, 9, 2), Ok(()));
    assert_eq!(retry.finish(), [0xab, 0x01]);
}
