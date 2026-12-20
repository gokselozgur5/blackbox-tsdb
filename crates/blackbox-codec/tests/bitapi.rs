use blackbox_codec::{BitReader, BitWriter, SliceBitReader, VecBitWriter};

fn write_client_fields(writer: &mut impl BitWriter) {
    writer.write_bit(true);
    writer.write_bits(0b01011, 5);
    writer.write_bits(0, 0);
    writer.write_bits(0x00ab, 8);
    writer.write_bit(false);
}

#[test]
fn recovers_client_writes_with_a_borrowed_reader() {
    let mut writer = VecBitWriter::default();
    write_client_fields(&mut writer);
    let bytes = writer.finish();

    // Independent fixture: bits 1 01011 10101011 0, then one pad bit.
    assert_eq!(
        bytes,
        [0xae, 0xac],
        "first failing input: client field stream"
    );

    let mut reader = SliceBitReader::new(&bytes, 15).expect("borrowed reader");
    let recovered = [
        reader.read_bit().map(u64::from),
        reader.read_bits(5),
        reader.read_bits(0),
        reader.read_bits(8),
        reader.read_bit().map(u64::from),
    ];
    let expected = [1, 0b01011, 0, 0x00ab, 0];
    for (index, (got, want)) in recovered.iter().zip(expected).enumerate() {
        assert_eq!(*got, Ok(want), "first failing input at field {index}");
    }
    assert_eq!(
        reader.remaining_bits(),
        0,
        "logical end after client fields"
    );
}
