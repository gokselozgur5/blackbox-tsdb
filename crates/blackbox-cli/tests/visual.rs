use blackbox_cli::{trace_points, trace_view};
use blackbox_wal::{encode_sample, Sample, SeriesId, WalHeader};
use std::{fs, path::PathBuf};

/// Write a one-file recording holding `(series, t_ns, value)` rows.
fn recording(name: &str, rows: &[(u32, i64, f64)]) -> (PathBuf, Vec<u8>) {
    let dir = std::env::temp_dir().join(format!("blackbox-visual-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    let mut bytes = header.encode().to_vec();
    for &(series, t_ns, value) in rows {
        let sample = Sample { t_ns, value };
        bytes.extend(encode_sample(SeriesId(series), sample, bytes.len() as u64).unwrap());
    }
    fs::write(dir.join("ingest.wal"), &bytes).unwrap();
    (dir, bytes)
}

#[test]
fn selected_range_bounds_the_visible_points() {
    let rows: Vec<_> = (0..100).map(|t| (3, t, t as f64)).collect();
    let (dir, before) = recording("range", &rows);
    let points = trace_points(&dir, SeriesId(3), 10, 20, 5).unwrap();
    assert_eq!(points.len(), 5);
    assert_eq!(points.first().map(|p| (p.t_ns, p.value)), Some((10, 10.0)));
    assert_eq!(points.last().map(|p| (p.t_ns, p.value)), Some((20, 20.0)));
    assert!(trace_points(&dir, SeriesId(3), 200, 300, 5)
        .unwrap()
        .is_empty());
    assert_eq!(fs::read(dir.join("ingest.wal")).unwrap(), before);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn resizing_the_column_budget_leaves_the_recording_unchanged() {
    let rows: Vec<_> = (0..100).map(|t| (3, t, t as f64)).collect();
    let (dir, before) = recording("resize", &rows);
    let times = |columns| {
        let points = trace_points(&dir, SeriesId(3), 10, 20, columns).unwrap();
        points.iter().map(|p| p.t_ns).collect::<Vec<_>>()
    };
    assert_eq!(times(0), Vec::<i64>::new());
    assert_eq!(times(1), [20]);
    assert_eq!(times(2), [10, 20]);
    assert_eq!(times(80), (10..=20).collect::<Vec<_>>());
    assert_eq!(fs::read(dir.join("ingest.wal")).unwrap(), before);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn slower_series_align_to_the_first_without_looking_ahead() {
    let rows = [(1, 10, 1.0), (1, 20, 2.0), (1, 30, 3.0), (2, 15, 7.0)];
    let (dir, before) = recording("aligned", &rows);
    let view = |start, end| {
        let mut out = Vec::new();
        let series = [SeriesId(1), SeriesId(2)];
        trace_view(&dir, &series, start, end, 80, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    };
    assert_eq!(
        view(10, 30),
        "t_ns series_1 series_2\n10 1 -\n20 2 7\n30 3 7\n"
    );
    assert_eq!(view(40, 50), "t_ns series_1 series_2\n");
    assert_eq!(fs::read(dir.join("ingest.wal")).unwrap(), before);
    fs::remove_dir_all(dir).unwrap();
}
