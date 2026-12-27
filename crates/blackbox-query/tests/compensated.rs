use blackbox_query::aggregate::aggregate;
use blackbox_query::compensated::compensated;

#[test]
fn compares_alternating_large_and_small_values_to_independent_reference() {
    // 2^53 cannot absorb 1.0 under IEEE-754 addition.
    let large = 9_007_199_254_740_992.0;
    let timestamps = [0, 1, 2, 3, 4, 5, 6, 7];
    let values = [large, 1.0, -large, 1.0, large, 1.0, -large, 1.0];
    let rows = compensated(&timestamps, &values, 10).expect("compensated");
    assert_eq!(rows.len(), 1);
    // Independent reference: four unit samples survive cancellation.
    let independent = 4.0;
    assert_eq!(rows[0].sum, independent);
    let direct = aggregate(&timestamps, &values, 10).expect("aggregate");
    assert_ne!(direct[0].sum, independent);
    assert_eq!(timestamps, [0, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(values, [large, 1.0, -large, 1.0, large, 1.0, -large, 1.0]);
}

#[test]
fn keeps_count_and_extrema_identical_and_reports_nonfinite_policy() {
    let finite_t = [0, 1, 2];
    let finite_v = [3.0, -1.0, 2.0];
    let finite = compensated(&finite_t, &finite_v, 10).expect("finite");
    let finite_direct = aggregate(&finite_t, &finite_v, 10).expect("direct");
    assert_eq!(finite[0].count, finite_direct[0].count);
    assert_eq!(finite[0].min, finite_direct[0].min);
    assert_eq!(finite[0].max, finite_direct[0].max);

    let timestamps = [0, 1, 2, 10, 11];
    let values = [f64::NEG_INFINITY, f64::NAN, 4.0, f64::INFINITY, 1.0];
    let rows = compensated(&timestamps, &values, 10).expect("compensated");
    let direct = aggregate(&timestamps, &values, 10).expect("aggregate");
    assert_eq!(rows.len(), direct.len());
    for (row, base) in rows.iter().zip(&direct) {
        assert_eq!(row.window, base.window);
        assert_eq!(row.count, base.count);
        assert_eq!(row.min.is_nan(), base.min.is_nan());
        assert_eq!(row.max.is_nan(), base.max.is_nan());
        if !base.min.is_nan() {
            assert_eq!(row.min, base.min);
            assert_eq!(row.max, base.max);
        }
    }
    // Nonfinite policy: NaN poisons the compensated sum; infinities follow
    // IEEE-754 addition after the compensation term is dropped.
    assert!(rows[0].sum.is_nan());
    assert_eq!(rows[1].sum, f64::INFINITY);
    assert_eq!(rows[0].count, 3);
    assert_eq!(rows[1].count, 2);
}

#[test]
fn finite_values_that_overflow_give_the_ieee_infinity() {
    let timestamps = [0, 1];
    for (value, expected) in [(1e308, f64::INFINITY), (-1e308, f64::NEG_INFINITY)] {
        let values = [value, value];
        let rows = compensated(&timestamps, &values, 10).expect("compensated");
        let direct = aggregate(&timestamps, &values, 10).expect("aggregate");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].sum, expected);
        assert_eq!(rows[0].sum, direct[0].sum);
    }
}

#[test]
fn a_window_of_negative_zeros_keeps_the_sign() {
    let negative = (-0.0f64).to_bits();
    let cases: [(&[i64], &[f64], u64); 3] = [
        (&[0], &[-0.0], negative),
        (&[0, 1], &[-0.0, -0.0], negative),
        (&[0, 1], &[-0.0, 0.0], 0.0f64.to_bits()),
    ];
    for (timestamps, values, expected) in cases {
        let rows = compensated(timestamps, values, 10).expect("compensated");
        let direct = aggregate(timestamps, values, 10).expect("aggregate");
        assert_eq!(rows[0].sum.to_bits(), expected, "{values:?}");
        assert_eq!(rows[0].sum.to_bits(), direct[0].sum.to_bits(), "{values:?}");
    }
}
