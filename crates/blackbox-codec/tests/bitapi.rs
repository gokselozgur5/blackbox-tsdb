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

#[test]
fn pads_partial_bytes_and_accepts_capacity_aware_writes() {
    assert!(
        VecBitWriter::default().finish().is_empty(),
        "first failing input: empty output"
    );

    let mut writer = VecBitWriter::default();
    writer.write_bits(0b101, 3);
    let bytes = writer.finish();
    assert_eq!(bytes, [0xa0], "first failing input: partial last byte");
    assert_eq!(bytes[0] & 0b0001_1111, 0, "padding bits must stay zero");

    let mut reader = SliceBitReader::new(&bytes, 3).expect("partial borrowed reader");
    assert_eq!(reader.read_bits(3), Ok(0b101), "partial field recovery");
    assert!(
        reader.read_bit().is_err(),
        "padding is outside the logical end"
    );

    let mut capped = VecBitWriter::default();
    capped
        .try_write_bits(0b101, 3, 1)
        .expect("capacity-aware helper");
    BitWriter::write_bit(&mut capped, false);
    BitWriter::write_bits(&mut capped, 0b11, 2);
    let capped_bytes = capped.finish();
    assert_eq!(
        capped_bytes,
        [0xac],
        "first failing input: capacity helper then trait writes"
    );
    let mut capped_reader =
        SliceBitReader::new(&capped_bytes, 6).expect("capacity borrowed reader");
    assert_eq!(capped_reader.read_bits(3), Ok(0b101));
    assert_eq!(capped_reader.read_bit(), Ok(false));
    assert_eq!(capped_reader.read_bits(2), Ok(0b11));
}
