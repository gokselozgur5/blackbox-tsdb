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

/// The outcome of looking backward from one left sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AsofOutcome {
    /// The latest eligible right sample and its age in nanoseconds.
    Matched { right: Sample, age_ns: u64 },
    /// No right sample exists at or before the left timestamp.
    NoHistory,
    /// The latest right sample exceeds the maximum age.
    Stale,
}

/// One left sample and the outcome of its backward lookup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AsofReportRow {
    pub left: Sample,
    pub outcome: AsofOutcome,
}

/// Report backward matches with their age, or why a match is missing.
///
/// Inputs and ties follow [`backward`]. The maximum age in nanoseconds is
/// inclusive. `None` disables the limit and a negative limit rejects every
/// candidate. Match ages can span the full distance between two `i64` timestamps.
pub fn backward_report(
    left: &[Sample],
    right: &[Sample],
    max_age_ns: Option<i64>,
) -> Vec<AsofReportRow> {
    backward_candidates(left, right)
        .map(|(left, candidate)| {
            let outcome = match candidate {
                None => AsofOutcome::NoHistory,
                Some(right) => {
                    let age_ns = age_ns(left, right);
                    if within_tolerance(age_ns, max_age_ns) {
                        AsofOutcome::Matched { right, age_ns }
                    } else {
                        AsofOutcome::Stale
                    }
                }
            };
            AsofReportRow { left, outcome }
        })
        .collect()
}
