use blackbox_query::aggregate::{aggregate, combine, CombineError, WindowAggregate};
use blackbox_query::windows::Window;

const TIMES: [i64; 6] = [0, 1, 2, 3, 4, 5];
const VALUES: [f64; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];

fn part(from: usize, to: usize) -> Vec<WindowAggregate> {
    aggregate(&TIMES[from..to], &VALUES[from..to], 10).expect("aggregate")
}

#[test]
fn split_window_with_an_empty_fragment_matches_the_whole_column() {
    let rows = combine(&[part(0, 2), part(2, 2), part(2, 6)]).expect("combine");
    assert_eq!(rows, part(0, 6));
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].min, rows[0].max), (1.0, 6.0));
    assert_eq!((rows[0].sum, rows[0].count), (21.0, 6));
}

#[test]
fn rejects_rows_from_a_different_window_width_or_alignment() {
    let narrow = part(0, 6);
    let expected = narrow[0].window;
    for (left_ns, right_ns) in [(0, 20), (5, 15), (10, 30)] {
        let found = Window { left_ns, right_ns };
        let other = vec![WindowAggregate {
            window: found,
            ..narrow[0]
        }];
        assert_eq!(
            combine(&[narrow.clone(), other]),
            Err(CombineError::GridMismatch { expected, found })
        );
    }
}

#[test]
fn every_three_way_split_matches_one_pass_across_windows() {
    let times = [-3, 0, 4, 11, 12, 25];
    let whole = aggregate(&times, &VALUES, 10).expect("aggregate");
    let piece = |from: usize, to: usize| {
        aggregate(&times[from..to], &VALUES[from..to], 10).expect("aggregate")
    };
    for first in 0..=times.len() {
        for second in first..=times.len() {
            let parts = [piece(0, first), piece(first, second), piece(second, 6)];
            assert_eq!(combine(&parts), Ok(whole.clone()), "{first} {second}");
        }
    }
}

#[test]
fn nan_extrema_survive_combining_in_either_order() {
    let nan = aggregate(&[0], &[f64::NAN], 10).expect("aggregate");
    let finite = aggregate(&[1], &[2.0], 10).expect("aggregate");
    for parts in [[nan.clone(), finite.clone()], [finite, nan]] {
        let rows = combine(&parts).expect("combine");
        assert_eq!((rows.len(), rows[0].count), (1, 2));
        assert!(rows[0].min.is_nan() && rows[0].max.is_nan() && rows[0].sum.is_nan());
    }
}

/// `2 * (n - 1) * u * sum(|x_i|)` with `u = EPSILON / 2`, as documented on `combine`.
fn split_bound(values: &[f64]) -> f64 {
    let magnitude: f64 = values.iter().map(|x| x.abs()).sum();
    2.0 * (values.len() - 1) as f64 * (f64::EPSILON / 2.0) * magnitude
}

/// Splits `values`, all in one window, at `first` and `second`, checks the
/// combined row against one pass and returns whether the two sums differ.
fn split_differs(values: &[f64], first: usize, second: usize) -> bool {
    let times: Vec<i64> = (0..values.len() as i64).collect();
    let piece = |from: usize, to: usize| {
        aggregate(&times[from..to], &values[from..to], 100).expect("aggregate")
    };
    let whole = piece(0, values.len())[0];
    let parts = [
        piece(0, first),
        piece(first, second),
        piece(second, values.len()),
    ];
    let rows = combine(&parts).expect("combine");
    assert_eq!(rows.len(), 1);
    let row = rows[0];
    assert_eq!(
        (row.window, row.count, row.min, row.max),
        (whole.window, whole.count, whole.min, whole.max)
    );
    let error = (row.sum - whole.sum).abs();
    assert!(error <= split_bound(values), "{first} {second}: {error:e}");
    row.sum != whole.sum
}

#[test]
fn inexact_split_sum_differs_from_one_pass_within_the_bound() {
    assert!(split_differs(&[0.1, 0.2, 0.3], 1, 3));
}

#[test]
fn every_split_of_an_inexact_column_stays_within_the_bound() {
    // Two-way splits are the three-way splits with an empty fragment.
    let values = [0.1, 0.2, 0.3, -0.7, 1.1, 2300.7, -0.9, 0.001, -2300.1, 0.4];
    let mut differing = 0;
    for first in 0..=values.len() {
        for second in first..=values.len() {
            differing += usize::from(split_differs(&values, first, second));
        }
    }
    assert!(
        differing > 0,
        "the column must round differently when split"
    );
}
