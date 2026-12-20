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
