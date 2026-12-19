use blackbox_codec::DeltaEncoder;

fn append_expected(bytes: &mut Vec<u8>, record: u128, width: u32) {
    let padded = (record << (128 - width)).to_be_bytes();
    bytes.extend_from_slice(&padded[..width.div_ceil(8) as usize]);
}

#[test]
fn encodes_both_sides_of_every_signed_tier_boundary() {
    let cases = [
        (-2048, 0xf_ffff_ffff_ffff_f800, 68),
        (-2047, 0xe000, 16),
        (-256, 0xe6ff, 16),
        (-255, 0xc00, 12),
        (-64, 0xcbf, 12),
        (-63, 0x100, 9),
        (-1, 0x13e, 9),
        (0, 0, 1),
        (1, 0x140, 9),
        (64, 0x17f, 9),
        (65, 0xd40, 12),
        (256, 0xdff, 12),
        (257, 0xe900, 16),
        (2048, 0xefff, 16),
        (2049, 0xf_0000_0000_0000_0801, 68),
    ];

    for (change, record, width) in cases {
        let mut encoder = DeltaEncoder::default();
        encoder.push(0).unwrap();
        encoder.push(2048).unwrap();
        encoder.push(4096 + change).unwrap();

        let mut expected = vec![0; 8];
        expected.extend_from_slice(&[0xef, 0xff]);
        append_expected(&mut expected, record, width);
        assert_eq!(encoder.finish(), expected, "change {change}");
    }
}
