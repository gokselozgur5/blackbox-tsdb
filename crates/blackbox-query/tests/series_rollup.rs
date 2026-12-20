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
}
