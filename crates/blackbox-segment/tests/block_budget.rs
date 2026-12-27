use blackbox_segment::block_budget::split_by_budget;
use blackbox_segment::blocks::{decode_block, encode_block, BlockError, Sample, SeriesId};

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

#[test]
fn splits_on_the_byte_budget_before_the_sample_limit() {
    let input = samples();
    let budget = encode_block(SERIES, &input[..5]).unwrap().len();
    assert!(encode_block(SERIES, &input[..6]).unwrap().len() > budget);
    assert_eq!(counts(&input, budget, 8)[0], 5);
}

#[test]
fn splits_on_the_sample_limit() {
    assert_eq!(counts(&samples(), usize::MAX, 3), [3, 3, 2]);
}

#[test]
fn keeps_each_oversized_sample_in_its_own_block() {
    assert_eq!(counts(&samples(), 1, 8), [1; 8]);
}

#[test]
fn handles_empty_input_and_a_zero_limit() {
    assert_eq!(split_by_budget(SERIES, &[], 64, 0), Ok(Vec::new()));
    let result = split_by_budget(SERIES, &samples(), 64, 0);
    assert_eq!(result, Err(BlockError::EmptyBlock));
}

#[test]
fn splits_at_a_gap_that_one_block_cannot_encode() {
    let pair =
        |first, second| [(first, 1.0), (second, 2.0)].map(|(t_ns, value)| Sample { t_ns, value });
    let gap = pair(i64::MIN, i64::MAX);
    assert_eq!(counts(&gap, usize::MAX, 8), [1, 1]);
    assert_eq!(counts(&gap, 1, 8), [1, 1]);
    // Other probe errors still reach the caller.
    let result = split_by_budget(SERIES, &pair(2, 1), usize::MAX, 8);
    let unordered = blackbox_codec::DeltaError::OutOfOrderTimestamp;
    assert_eq!(result, Err(BlockError::TimestampEncode(unordered)));
}

#[test]
fn keeps_the_longest_prefix_before_a_gap() {
    let series = |times: &[i64]| -> Vec<Sample> {
        let sample = |&t_ns| Sample { t_ns, value: 1.0 };
        times.iter().map(sample).collect()
    };
    let min = i64::MIN;
    let short = series(&[min, min + 1, min + 2, i64::MAX]);
    assert_eq!(counts(&short, usize::MAX, 8), [3, 1]);
    // Here a bisecting probe also meets the gap.
    let (low, max) = ([min, min + 1, min + 2, min + 3, min + 4], i64::MAX);
    let long = series(&[&low[..], &[max - 2, max - 1, max]].concat());
    assert_eq!(counts(&long, usize::MAX, 8), [5, 3]);
}

#[test]
fn rejects_a_decrease_at_a_block_boundary() {
    let series = |times: [i64; 3]| times.map(|t_ns| Sample { t_ns, value: 1.0 });
    for limit in [1, 2, 3] {
        let unordered = blackbox_codec::DeltaError::OutOfOrderTimestamp;
        let result = split_by_budget(SERIES, &series([1, 5, 3]), usize::MAX, limit);
        let expected = Err(BlockError::TimestampEncode(unordered));
        assert_eq!(result, expected, "limit {limit}");
    }
    // Equal timestamps across the boundary stay valid.
    assert_eq!(counts(&series([1, 5, 5]), usize::MAX, 2), [2, 1]);
}
