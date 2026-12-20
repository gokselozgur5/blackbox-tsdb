use blackbox_query::windows::{partition_origin, window, window_origin, Window};

fn floor_edges(t_ns: i64, width: i64, origin_ns: i64) -> (i64, i64) {
    let delta = i128::from(t_ns) - i128::from(origin_ns);
    let width_i = i128::from(width);
    let left = i128::from(origin_ns) + delta.div_euclid(width_i) * width_i;
    (
        i64::try_from(left).unwrap(),
        i64::try_from(left + width_i).unwrap(),
    )
}

#[test]
fn compares_shifted_windows_with_floor_division() {
    let width = 10;
    let cases = [
        (-11, -7),
        (-7, -7),
        (-1, -7),
        (0, 3),
        (3, 3),
        (12, 3),
        (13, 3),
    ];
    for (t_ns, origin_ns) in cases {
        let (left_ns, right_ns) = floor_edges(t_ns, width, origin_ns);
        assert_eq!(
            window_origin(t_ns, width, origin_ns),
            Ok(Window { left_ns, right_ns })
        );
        assert!(left_ns <= t_ns && t_ns < right_ns);
    }

    let timestamps = [-11, -7, -1, 0, 3, 12, 13];
    let origin_ns = -7;
    let expected: Vec<_> = timestamps
        .iter()
        .map(|&t_ns| {
            let (left_ns, right_ns) = floor_edges(t_ns, width, origin_ns);
            Window { left_ns, right_ns }
        })
        .collect();
    assert_eq!(
        partition_origin(&timestamps, width, origin_ns),
        Ok(expected)
    );
    assert_eq!(timestamps, [-11, -7, -1, 0, 3, 12, 13]);
    assert_eq!(window_origin(9, width, 0), window(9, width));
}
