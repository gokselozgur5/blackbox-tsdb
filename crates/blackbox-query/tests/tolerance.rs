use blackbox_query::asof::{AsofOutcome, AsofReportRow, backward_report};
use blackbox_segment::blocks::Sample;

fn sample(t_ns: i64) -> Sample {
    Sample { t_ns, value: 1.0 }
}

#[test]
fn reports_history_gaps_and_the_inclusive_tolerance_edge() {
    use AsofOutcome::{Matched, NoHistory, Stale};

    let left = [9, 10, 12, 15, 16, 99, 100].map(sample);
    let right = [10, 100].map(sample);
    let expected = [
        NoHistory,
        Matched {
            right: right[0],
            age_ns: 0,
        },
        Matched {
            right: right[0],
            age_ns: 2,
        },
        Matched {
            right: right[0],
            age_ns: 5,
        },
        Stale,
        Stale,
        Matched {
            right: right[1],
            age_ns: 0,
        },
    ];
    assert_eq!(
        backward_report(&left, &right, Some(5)),
        left.into_iter()
            .zip(expected)
            .map(|(left, outcome)| AsofReportRow { left, outcome })
            .collect::<Vec<_>>()
    );
}

#[test]
fn reports_the_full_timestamp_span_and_checks_it_against_the_limit() {
    let left = [sample(i64::MAX)];
    let right = [sample(i64::MIN)];
    assert_eq!(
        backward_report(&left, &right, None)[0].outcome,
        AsofOutcome::Matched {
            right: right[0],
            age_ns: u64::MAX
        }
    );
    assert_eq!(
        backward_report(&left, &right, Some(i64::MAX))[0].outcome,
        AsofOutcome::Stale
    );
}
