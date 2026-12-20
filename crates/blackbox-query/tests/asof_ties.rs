use blackbox_query::asof::backward;
use blackbox_segment::blocks::Sample;

fn sample(t_ns: i64, value: f64) -> Sample {
    Sample { t_ns, value }
}

fn ordered_reference(left: &[Sample], right: &[Sample]) -> Vec<Option<Sample>> {
    left.iter()
        .map(|probe| {
            right
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, candidate)| candidate.t_ns <= probe.t_ns)
                .max_by_key(|(index, candidate)| (candidate.t_ns, *index))
                .map(|(_, candidate)| candidate)
        })
        .collect()
}

#[test]
fn matches_repeated_timestamp_across_two_right_chunks() {
    let left = [sample(9, 1.0), sample(10, 2.0), sample(12, 3.0)];
    let first = [sample(4, 10.0), sample(10, 20.0)];
    let second = [sample(10, 21.0), sample(10, 22.0), sample(16, 30.0)];
    let mut right = first.to_vec();
    right.extend_from_slice(&second);
    let expected = ordered_reference(&left, &right);
    let rows = backward(&left, &right, None);
    assert_eq!(rows.len(), left.len());
    let actual: Vec<_> = rows.iter().map(|row| row.right).collect();
    assert_eq!(actual, expected);
    assert_eq!(expected, [Some(first[0]), Some(second[1]), Some(second[1])]);
    assert_eq!(first[1], sample(10, 20.0));
    assert_eq!(second[0], sample(10, 21.0));
}

#[test]
fn keeps_last_tied_sample_and_unmatched_rows_when_right_ends() {
    // Tie policy: equal right timestamps keep the last sample in input order.
    let left = [
        sample(0, 1.0),
        sample(5, 2.0),
        sample(8, 3.0),
        sample(11, 4.0),
    ];
    let right = [sample(5, 7.0), sample(5, 8.0)];
    let rows = backward(&left, &right, None);
    assert_eq!(rows.len(), left.len());
    let actual: Vec<_> = rows.iter().map(|row| row.right).collect();
    assert_eq!(
        actual,
        [
            None,
            Some(sample(5, 8.0)),
            Some(sample(5, 8.0)),
            Some(sample(5, 8.0))
        ]
    );
    let unmatched = backward(&left, &[], None);
    assert_eq!(unmatched.len(), left.len());
    assert!(unmatched.iter().all(|row| row.right.is_none()));
    assert_eq!(left[0], sample(0, 1.0));
    assert_eq!(right[0], sample(5, 7.0));
}
