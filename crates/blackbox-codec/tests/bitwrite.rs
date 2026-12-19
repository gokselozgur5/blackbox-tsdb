use blackbox_codec::{BitWriter, VecBitWriter};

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
