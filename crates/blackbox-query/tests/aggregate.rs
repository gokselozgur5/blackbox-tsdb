use blackbox_query::aggregate::{aggregate, WindowAggregate};
use blackbox_query::windows::window;

fn scalar_windows(timestamps: &[i64], values: &[f64], width: i64) -> Vec<WindowAggregate> {
    let mut rows = Vec::new();
    for (&t_ns, &value) in timestamps.iter().zip(values) {
        let current = window(t_ns, width).expect("window");
        match rows.last_mut() {
            Some(row) if row.window == current => {
                row.min = row.min.min(value);
                row.max = row.max.max(value);
                row.sum += value;
                row.count += 1;
            }
            _ => rows.push(WindowAggregate {
                window: current,
                min: value,
                max: value,
                sum: value,
                count: 1,
            }),
        }
    }
    rows
}

#[test]
fn matches_scalar_reference_on_irregular_windows_and_partial_tail() {
    let timestamps = [-3, 0, 4, 11, 12, 25];
    let values = [3.0, 1.0, 4.0, 2.0, 8.0, 5.0];
    let width = 10;
    let rows = aggregate(&timestamps, &values, width).expect("aggregate");
    assert_eq!(rows, scalar_windows(&timestamps, &values, width));
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[3].count, 1);
    assert_eq!(rows[3].window.left_ns, 20);
    assert_eq!(rows[3].window.right_ns, 30);
    assert_eq!(timestamps, [-3, 0, 4, 11, 12, 25]);
    assert_eq!(values, [3.0, 1.0, 4.0, 2.0, 8.0, 5.0]);
}
