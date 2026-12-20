use blackbox_query::windows::{partition, window, Window, WindowError};

#[test]
fn compares_known_timestamps_across_the_epoch() {
    let width = 10;
    let cases = [
        (-11, -20, -10),
        (-10, -10, 0),
        (-1, -10, 0),
        (0, 0, 10),
        (9, 0, 10),
        (10, 10, 20),
    ];
    for (t_ns, left_ns, right_ns) in cases {
        assert_eq!(window(t_ns, width), Ok(Window { left_ns, right_ns }));
        assert!(left_ns <= t_ns && t_ns < right_ns);
    }

    let timestamps = [-11, -10, -1, 0, 9, 10];
    let expected: Vec<_> = cases
        .into_iter()
        .map(|(_, left_ns, right_ns)| Window { left_ns, right_ns })
        .collect();
    assert_eq!(partition(&timestamps, width), Ok(expected));
    assert_eq!(timestamps, [-11, -10, -1, 0, 9, 10]);
}

#[test]
fn rejects_nonpositive_width_and_detects_i64_overflow() {
    for width in [0, -1, i64::MIN] {
        assert_eq!(
            window(0, width),
            Err(WindowError::NonPositiveWidth { width })
        );
        assert_eq!(
            partition(&[0, 1], width),
            Err(WindowError::NonPositiveWidth { width })
        );
    }

    assert_eq!(
        window(i64::MAX, 1),
        Err(WindowError::Overflow {
            t_ns: i64::MAX,
            width: 1
        })
    );
    assert_eq!(
        window(i64::MIN, 3),
        Err(WindowError::Overflow {
            t_ns: i64::MIN,
            width: 3
        })
    );
    let timestamps = [0, i64::MAX];
    assert_eq!(
        partition(&timestamps, 1),
        Err(WindowError::Overflow {
            t_ns: i64::MAX,
            width: 1
        })
    );
    assert_eq!(timestamps, [0, i64::MAX]);
}
