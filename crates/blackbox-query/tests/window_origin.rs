use blackbox_query::windows::{partition_origin, window, window_origin, Window, WindowError};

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

#[test]
fn rejects_unrepresentable_edges_before_arithmetic_wraps() {
    for width in [0, -1, i64::MIN] {
        assert_eq!(
            window_origin(0, width, 3),
            Err(WindowError::NonPositiveWidth { width })
        );
    }
    assert_eq!(
        window_origin(i64::MAX, 1, 0),
        Err(WindowError::Overflow {
            t_ns: i64::MAX,
            width: 1
        })
    );
    assert_eq!(
        window_origin(i64::MIN, 3, 0),
        Err(WindowError::Overflow {
            t_ns: i64::MIN,
            width: 3
        })
    );
    assert_eq!(
        window_origin(i64::MAX, 1, -1),
        Err(WindowError::Overflow {
            t_ns: i64::MAX,
            width: 1
        })
    );
    let timestamps = [0, i64::MAX];
    assert_eq!(
        partition_origin(&timestamps, 1, 0),
        Err(WindowError::Overflow {
            t_ns: i64::MAX,
            width: 1
        })
    );
    assert_eq!(timestamps, [0, i64::MAX]);
}

#[test]
fn keeps_half_open_bucket_ownership_across_the_origin() {
    let width = 10;
    let origin_ns = 3;
    let owned = window_origin(12, width, origin_ns).unwrap();
    let next = window_origin(13, width, origin_ns).unwrap();
    assert_eq!(
        owned,
        Window {
            left_ns: 3,
            right_ns: 13
        }
    );
    assert_eq!(
        next,
        Window {
            left_ns: 13,
            right_ns: 23
        }
    );
    assert!(owned.left_ns <= 12 && 12 < owned.right_ns);
    assert_eq!(next.left_ns, owned.right_ns);
    assert!(13 >= next.left_ns && 13 < next.right_ns);
}
