use blackbox_query::aggregate::{aggregate, combine, WindowAggregate};

const TIMES: [i64; 6] = [0, 1, 2, 3, 4, 5];
const VALUES: [f64; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];

fn part(from: usize, to: usize) -> Vec<WindowAggregate> {
    aggregate(&TIMES[from..to], &VALUES[from..to], 10).expect("aggregate")
}

#[test]
fn split_window_with_an_empty_fragment_matches_the_whole_column() {
    let rows = combine(&[part(0, 2), part(2, 2), part(2, 6)]);
    assert_eq!(rows, part(0, 6));
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].min, rows[0].max), (1.0, 6.0));
    assert_eq!((rows[0].sum, rows[0].count), (21.0, 6));
}
