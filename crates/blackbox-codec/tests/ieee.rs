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

#[test]
fn preserves_xor_window_boundaries() {
    let bit_32 = 1 << 32;
    let bit_31 = 1 << 31;
    let sign = 1 << 63;
    let streams: &[(&[u64], &[usize])] = &[
        // Fresh windows for 31 and 32 leading zeros, followed by a repeat
        // and reuse with more trailing zeros than the stored window.
        (
            &[0, bit_32, bit_32 | bit_31, bit_32 | bit_31, bit_31],
            &[64, 78, 93, 94, 98],
        ),
        // A signed-zero repeat preserves the sign window. A full-width
        // XOR then replaces it and is reused for the low bit and sign bit.
        (
            &[0, sign, sign, 0, sign | 1, sign, 0],
            &[64, 78, 79, 82, 159, 225, 291],
        ),
    ];

    for (stream_index, &(samples, lengths)) in streams.iter().enumerate() {
        for (index, &expected_length) in lengths.iter().enumerate() {
            assert_eq!(
                assert_round_trip(&samples[..=index]),
                expected_length,
                "stream {stream_index}, length after sample {index}"
            );
        }
    }
}
