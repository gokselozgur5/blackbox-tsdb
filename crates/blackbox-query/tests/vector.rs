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
