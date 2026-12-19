use blackbox_segment::blocks::{decode_block, encode_block, Sample, SeriesId};

fn sample(t_ns: i64, bits: u64) -> Sample {
    Sample {
        t_ns,
        value: f64::from_bits(bits),
    }
}

#[test]
fn decodes_differently_sized_blocks_in_isolation() {
    let nan = 0x7ff8_0000_0000_0042;
    let short = [sample(-7, nan)];
    let long = [
        sample(2, nan),
        sample(2, 0),
        sample(30, (-0.0f64).to_bits()),
    ];
    let mut bytes = encode_block(SeriesId(17), &short).unwrap();
    let split = bytes.len();
    bytes.extend(encode_block(SeriesId(21), &long).unwrap());
    assert_ne!(split, bytes.len() - split);

    for (encoded, id, expected, bounds) in [
        (&bytes[split..], 21, long.as_slice(), (2, 30)),
        (&bytes[..split], 17, short.as_slice(), (-7, -7)),
    ] {
        let block = decode_block(encoded).unwrap();
        assert_eq!(block.header.series_id, SeriesId(id));
        assert_eq!(block.header.sample_count as usize, expected.len());
        assert_eq!(block.samples.len(), expected.len());
        assert_eq!(block.bounds(), Some(bounds));
        for (actual, expected) in block.samples.iter().zip(expected) {
            assert_eq!(actual.t_ns, expected.t_ns);
            assert_eq!(actual.value.to_bits(), expected.value.to_bits());
        }
    }
}
