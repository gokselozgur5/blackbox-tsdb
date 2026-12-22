//! Backward ASOF alignment of a fast stream with a slow stream.

use blackbox_segment::blocks::Sample;

/// One left sample paired with the last eligible right sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AsofRow {
    pub left: Sample,
    pub right: Option<Sample>,
}

/// Align each left sample with the last right sample at or before it.
///
/// Both slices must have nondecreasing timestamps. The input slices are
/// left unchanged. Equal right timestamps keep the last sample in input
/// order. A left sample before the first right timestamp stays unmatched.
///
/// When `max_age_ns` is `Some(age)`, a match whose lag exceeds `age`
/// nanoseconds is dropped. `None` leaves every backward match in place.
pub fn backward(left: &[Sample], right: &[Sample], max_age_ns: Option<i64>) -> Vec<AsofRow> {
    backward_candidates(left, right)
        .map(|(left, candidate)| AsofRow {
            left,
            right: candidate.filter(|right| within_tolerance(age_ns(left, *right), max_age_ns)),
        })
        .collect()
}

fn backward_candidates<'a>(
    left: &'a [Sample],
    right: &'a [Sample],
) -> impl Iterator<Item = (Sample, Option<Sample>)> + 'a {
    let mut index = 0;
    let mut last = None;
    left.iter().copied().map(move |sample| {
        while index < right.len() && right[index].t_ns <= sample.t_ns {
            last = Some(right[index]);
            index += 1;
        }
        (sample, last)
    })
}

fn age_ns(left: Sample, right: Sample) -> u64 {
    left.t_ns.abs_diff(right.t_ns)
}

fn within_tolerance(age_ns: u64, max_age_ns: Option<i64>) -> bool {
    max_age_ns.is_none_or(|max| i128::from(age_ns) <= i128::from(max))
}
