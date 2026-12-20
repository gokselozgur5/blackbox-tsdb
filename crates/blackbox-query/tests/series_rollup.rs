use blackbox_query::aggregate::{aggregate, WindowAggregate};
use blackbox_query::series_rollup::series_rollup;
use blackbox_segment::blocks::{Sample, SeriesId};

fn sample(t_ns: i64, value: f64) -> Sample {
    Sample { t_ns, value }
}

fn per_series(mixed: &[(SeriesId, Sample)], series: SeriesId, width: i64) -> Vec<WindowAggregate> {
    let timestamps: Vec<_> = mixed
        .iter()
        .filter(|(id, _)| *id == series)
        .map(|(_, s)| s.t_ns)
        .collect();
    let values: Vec<_> = mixed
        .iter()
        .filter(|(id, _)| *id == series)
        .map(|(_, s)| s.value)
        .collect();
    aggregate(&timestamps, &values, width).expect("per-series aggregate")
}

#[test]
fn compares_mixed_replay_to_separate_per_series_scans() {
    let mixed = [
        (SeriesId(2), sample(-3, 100.0)),
        (SeriesId(1), sample(0, 1.0)),
        (SeriesId(1), sample(4, 3.0)),
        (SeriesId(2), sample(11, 2.0)),
        (SeriesId(2), sample(12, 8.0)),
        (SeriesId(1), sample(25, 5.0)),
    ];
    let rows = series_rollup(&mixed, 10).expect("series rollup");
    for series in [SeriesId(1), SeriesId(2)] {
        let actual: Vec<_> = rows
            .iter()
            .filter(|(id, _)| *id == series)
            .map(|(_, row)| *row)
            .collect();
        assert_eq!(actual, per_series(&mixed, series, 10));
    }
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].1.min, 1.0);
    assert_eq!(rows[0].1.max, 3.0);
    assert_eq!(rows[1].1.min, 5.0);
    assert_eq!(rows[1].1.max, 5.0);
    assert_eq!(rows[2].1.min, 100.0);
    assert_eq!(rows[2].1.max, 100.0);
    assert_eq!(rows[3].1.min, 2.0);
    assert_eq!(rows[3].1.max, 8.0);
}

#[test]
fn keeps_extrema_and_empty_windows_inside_each_series() {
    let mixed = [
        (SeriesId(2), sample(-3, 100.0)),
        (SeriesId(1), sample(0, 1.0)),
        (SeriesId(1), sample(4, 3.0)),
        (SeriesId(2), sample(11, f64::NAN)),
        (SeriesId(2), sample(12, 8.0)),
        (SeriesId(1), sample(25, 5.0)),
    ];
    let rows = series_rollup(&mixed, 10).expect("series rollup");
    let first: Vec<_> = rows.iter().filter(|(id, _)| *id == SeriesId(1)).collect();
    let second: Vec<_> = rows.iter().filter(|(id, _)| *id == SeriesId(2)).collect();
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].1.min, 1.0);
    assert_eq!(first[0].1.max, 3.0);
    assert_eq!(first[0].1.window.left_ns, 0);
    assert_eq!(first[1].1.window.left_ns, 20);
    assert_eq!(second.len(), 2);
    assert_eq!(second[0].1.min, 100.0);
    assert_eq!(second[0].1.max, 100.0);
    assert_eq!(second[0].1.window.left_ns, -10);
    assert!(second[1].1.min.is_nan() && second[1].1.max.is_nan());
    assert_eq!(second[1].1.window.left_ns, 10);
}

#[test]
fn keeps_shared_window_extrema_inside_each_series() {
    let mixed = [
        (SeriesId(1), sample(1, 1.0)),
        (SeriesId(2), sample(2, 50.0)),
    ];
    let rows = series_rollup(&mixed, 10).expect("series rollup");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, SeriesId(1));
    assert_eq!(rows[0].1.window.left_ns, 0);
    assert_eq!(rows[0].1.window.right_ns, 10);
    assert_eq!(rows[0].1.min, 1.0);
    assert_eq!(rows[0].1.max, 1.0);
    assert_eq!(rows[1].0, SeriesId(2));
    assert_eq!(rows[1].1.window.left_ns, 0);
    assert_eq!(rows[1].1.window.right_ns, 10);
    assert_eq!(rows[1].1.min, 50.0);
    assert_eq!(rows[1].1.max, 50.0);
    for series in [SeriesId(1), SeriesId(2)] {
        let actual: Vec<_> = rows
            .iter()
            .filter(|(id, _)| *id == series)
            .map(|(_, row)| *row)
            .collect();
        assert_eq!(actual, per_series(&mixed, series, 10));
    }
}
