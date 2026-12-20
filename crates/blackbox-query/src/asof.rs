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
    let mut rows = Vec::with_capacity(left.len());
    let mut index = 0;
    let mut last = None;
    for &sample in left {
        while index < right.len() && right[index].t_ns <= sample.t_ns {
            last = Some(right[index]);
            index += 1;
        }
        let right = last.filter(|matched| match max_age_ns {
            None => true,
            Some(age) => (sample.t_ns as i128) - (matched.t_ns as i128) <= age as i128,
        });
        rows.push(AsofRow {
            left: sample,
            right,
        });
    }
    rows
}
