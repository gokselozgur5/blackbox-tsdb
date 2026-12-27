use blackbox_segment::block_budget::split_by_budget;
use blackbox_segment::blocks::{decode_block, encode_block, Sample, SeriesId};

const SERIES: SeriesId = SeriesId(1);

/// Four repeated values followed by four unrelated bit patterns.
fn samples() -> Vec<Sample> {
    let one = 1.0f64.to_bits();
    let noisy = [
        0x9e37_79b9_7f4a_7c15,
        0x2545_f491_4f6c_dd1d,
        0xd1b5_4a32_d192_ed03,
        0x6a09_e667_f3bc_c909,
    ];
    (1..)
        .zip([one; 4].into_iter().chain(noisy))
        .map(|(t_ns, bits)| Sample {
            t_ns,
            value: f64::from_bits(bits),
        })
        .collect()
}

fn bits(samples: &[Sample]) -> Vec<(i64, u64)> {
    let pair = |s: &Sample| (s.t_ns, s.value.to_bits());
    samples.iter().map(pair).collect()
}

/// Split, check that the blocks rebuild the input, and return their sample counts.
fn counts(input: &[Sample], budget: usize, limit: usize) -> Vec<u32> {
    let mut joined = Vec::new();
    let mut counts = Vec::new();
    for block in split_by_budget(SERIES, input, budget, limit).unwrap() {
        let decoded = decode_block(&block).unwrap();
        assert_eq!(decoded.header.series_id, SERIES);
        assert!(decoded.header.sample_count == 1 || block.len() <= budget);
        counts.push(decoded.header.sample_count);
        joined.extend(decoded.samples);
    }
    assert_eq!(bits(&joined), bits(input));
    counts
}
