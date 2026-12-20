use blackbox_query::asof::{backward, AsofRow};
use blackbox_segment::blocks::Sample;

fn sample(t_ns: i64, value: f64) -> Sample {
    Sample { t_ns, value }
}

#[test]
fn matches_400hz_imu_with_irregular_gnss() {
    let imu_period_ns = 2_500_000;
    let imu: Vec<_> = (0..8)
        .map(|step| sample(step * imu_period_ns, step as f64))
        .collect();
    let gnss = [
        sample(3_000_000, 10.0),
        sample(8_000_000, 20.0),
        sample(14_000_000, 30.0),
    ];
    let rows = backward(&imu, &gnss, None);
    let expected = [
        None,
        None,
        Some(gnss[0]),
        Some(gnss[0]),
        Some(gnss[1]),
        Some(gnss[1]),
        Some(gnss[2]),
        Some(gnss[2]),
    ];
    assert_eq!(rows.len(), imu.len());
    for (row, (left, right)) in rows.iter().zip(imu.iter().copied().zip(expected)) {
        assert_eq!(*row, AsofRow { left, right });
        if let Some(matched) = row.right {
            assert!(matched.t_ns <= row.left.t_ns);
        }
    }
    assert_eq!(imu[0], sample(0, 0.0));
    assert_eq!(gnss[0], sample(3_000_000, 10.0));
}

#[test]
fn keeps_unmatched_prefixes_and_rejects_future_or_stale_matches() {
    let imu = [
        sample(0, 1.0),
        sample(5, 2.0),
        sample(9, 3.0),
        sample(12, 4.0),
    ];
    let gnss = [sample(4, 10.0), sample(10, 20.0)];
    let rights = |max_age_ns| {
        backward(&imu, &gnss, max_age_ns)
            .into_iter()
            .map(|row| row.right)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rights(None),
        [None, Some(gnss[0]), Some(gnss[0]), Some(gnss[1])]
    );
    assert!(backward(&imu, &gnss, None)
        .iter()
        .all(|row| row.right.is_none_or(|right| right.t_ns <= row.left.t_ns)));
    assert_eq!(rights(Some(2)), [None, Some(gnss[0]), None, Some(gnss[1])]);
    assert_eq!(imu[0].t_ns, 0);
    assert_eq!(gnss[1], sample(10, 20.0));
}

#[test]
fn keeps_the_last_right_sample_when_timestamps_tie() {
    // Tie policy: duplicate right timestamps keep the last sample in input order.
    let imu = [sample(10, 1.0), sample(11, 2.0)];
    let gnss = [sample(10, 7.0), sample(10, 8.0), sample(10, 9.0)];
    let rows = backward(&imu, &gnss, None);
    assert_eq!(rows[0].right, Some(sample(10, 9.0)));
    assert_eq!(rows[1].right, Some(sample(10, 9.0)));
    assert_eq!(gnss[0], sample(10, 7.0));
}
