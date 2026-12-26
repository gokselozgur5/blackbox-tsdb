use blackbox_query::aggregate::aggregate;
use blackbox_query::vector::{reduce, ColumnSummary};

#[test]
fn nine_values_keep_the_tail_fragment() {
    let values = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0];
    let expected = ColumnSummary {
        count: 9,
        min: Some(1.0),
        max: Some(9.0),
        sum: 45.0,
    };
    assert_eq!(reduce(&values), expected);
}

#[test]
fn a_nan_makes_both_extrema_nan() {
    for position in 0..9 {
        let mut values = [1.0; 9];
        values[position] = f64::NAN;
        let summary = reduce(&values);
        assert!(summary.min.is_some_and(f64::is_nan), "{position}");
        assert!(summary.max.is_some_and(f64::is_nan), "{position}");
        assert!(summary.sum.is_nan(), "{position}");
    }
}

#[test]
fn mixed_lengths_match_the_scalar_path() {
    let column = [1e16, 0.1, -1e16, 0.2, -7.5, 0.3, 1e-9, 42.0, -0.4];
    for len in [0, 1, 3, 4, 5, 8, 9] {
        let values = &column[..len];
        let summary = reduce(values);
        let rows = aggregate(&vec![0; len], values, 1).expect("one window");
        assert_eq!(summary.count, len as u64);
        assert_eq!(summary.min, rows.first().map(|row| row.min), "{len}");
        assert_eq!(summary.max, rows.first().map(|row| row.max), "{len}");
        let scalar = rows.first().map_or(0.0, |row| row.sum);
        let magnitude: f64 = values.iter().map(|value| value.abs()).sum();
        let bound = len as f64 * f64::EPSILON * magnitude;
        assert!((summary.sum - scalar).abs() <= bound, "{len}");
    }
}
