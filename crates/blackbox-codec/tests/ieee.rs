use blackbox_codec::{XorDecoder, XorEncoder};

fn assert_round_trip(samples: &[u64]) -> usize {
    let mut encoder = XorEncoder::default();
    for (index, &bits) in samples.iter().enumerate() {
        encoder.push(bits).unwrap_or_else(|error| {
            panic!("sample {index} ({bits:#018x}): encode failed: {error}")
        });
    }

    let valid_bits = encoder.bit_len();
    let bytes = encoder.finish();
    assert_eq!(bytes.len(), valid_bits.div_ceil(8), "encoded byte length");
    let mut decoder = XorDecoder::new(&bytes, valid_bits).expect("invalid encoded bit length");
    for (index, &bits) in samples.iter().enumerate() {
        assert_eq!(
            decoder.next_bits(),
            Ok(Some(bits)),
            "sample {index}, expected {bits:#018x}"
        );
    }
    let end_index = samples.len();
    assert_eq!(decoder.next_bits(), Ok(None), "at index {end_index}");
    valid_bits
}

#[test]
fn preserves_ieee_binary64_edge_payloads() {
    assert_round_trip(&[
        0,
        0x8000_0000_0000_0000,
        0x0000_0000_0000_0001,
        0x000f_ffff_ffff_ffff,
        0x8000_0000_0000_0001,
        0x800f_ffff_ffff_ffff,
        0x0010_0000_0000_0000,
        0x7fef_ffff_ffff_ffff,
        0x7ff0_0000_0000_0000,
        0xfff0_0000_0000_0000,
        0x7ff0_0000_0000_0001,
        0x7ff0_0000_0000_0002,
        0x7ff8_0000_0000_0000,
        0x7fff_ffff_ffff_ffff,
        0xfff0_0000_0000_0001,
        0xfff8_0000_0000_0001,
        0,
    ]);
}
