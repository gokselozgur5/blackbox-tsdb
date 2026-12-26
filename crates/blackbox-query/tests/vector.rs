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
