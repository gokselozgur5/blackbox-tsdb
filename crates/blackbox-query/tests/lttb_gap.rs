use blackbox_query::lttb::{downsample_with_gaps, GapBudgetError};
use blackbox_segment::blocks::Sample;

fn fixture(timestamps: &[i64]) -> Vec<Sample> {
    timestamps
        .iter()
        .map(|&t_ns| Sample { t_ns, value: 0.0 })
        .collect()
}

#[test]
fn keeps_endpoints_and_marks_breaks_after_downsampling() {
    let mut samples = fixture(&[0, 1, 2, 3, 100, 101, 102, 103, 200]);
    samples[6].value = 10.0;
    let points = downsample_with_gaps(&samples, 6, 1).unwrap();
    let timestamps: Vec<_> = points.iter().map(|point| point.sample.t_ns).collect();
    let breaks: Vec<_> = points.iter().map(|point| point.break_before).collect();

    assert_eq!(timestamps, [0, 3, 100, 102, 103, 200]);
    assert_eq!(breaks, [false, false, true, false, false, true]);
}

#[test]
fn reports_minimum_budget_including_singletons() {
    let samples = fixture(&[i64::MIN, 0, 1, 2, i64::MAX]);
    assert_eq!(
        downsample_with_gaps(&samples, 3, 1),
        Err(GapBudgetError {
            threshold: 3,
            minimum: 4,
        })
    );

    let points = downsample_with_gaps(&samples, 4, 1).unwrap();
    let timestamps: Vec<_> = points.iter().map(|point| point.sample.t_ns).collect();
    assert_eq!(timestamps, [i64::MIN, 0, 2, i64::MAX]);
    assert!(downsample_with_gaps(&[], 0, 1).unwrap().is_empty());
}

#[test]
fn compares_the_full_timestamp_range_without_overflow() {
    let samples = fixture(&[i64::MIN, i64::MAX]);
    let joined = downsample_with_gaps(&samples, 2, u64::MAX).unwrap();
    let split = downsample_with_gaps(&samples, 2, u64::MAX - 1).unwrap();
    assert!(!joined[1].break_before);
    assert!(split[1].break_before);
}
