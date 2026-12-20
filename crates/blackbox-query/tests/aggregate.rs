use blackbox_query::aggregate::{aggregate, AggregateError, WindowAggregate};
use blackbox_query::windows::{window, WindowError};

fn scalar_windows(timestamps: &[i64], values: &[f64], width: i64) -> Vec<WindowAggregate> {
    let mut rows: Vec<WindowAggregate> = Vec::new();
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

#[test]
fn documents_empty_and_nonfinite_behavior_without_invented_observations() {
    // Empty columns emit no rows and invent no min, max, sum or count.
    assert_eq!(aggregate(&[], &[], 10), Ok(Vec::new()));
    assert_eq!(
        aggregate(&[], &[], 0),
        Err(AggregateError::Window(WindowError::NonPositiveWidth {
            width: 0
        }))
    );
    assert_eq!(
        aggregate(&[0], &[], 10),
        Err(AggregateError::LengthMismatch {
            timestamps: 1,
            values: 0
        })
    );

    let timestamps = [0, 1, 2, 10];
    let values = [f64::NEG_INFINITY, f64::NAN, 4.0, f64::INFINITY];
    let rows = aggregate(&timestamps, &values, 10).expect("aggregate");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].count, 3);
    assert!(rows[0].min.is_nan() && rows[0].max.is_nan() && rows[0].sum.is_nan());
    assert_eq!(rows[1].count, 1);
    assert_eq!(rows[1].min, f64::INFINITY);
    assert_eq!(rows[1].max, f64::INFINITY);
    assert_eq!(rows[1].sum, f64::INFINITY);
    assert_eq!(timestamps, [0, 1, 2, 10]);
}
