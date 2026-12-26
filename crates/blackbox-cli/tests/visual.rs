use blackbox_cli::trace_points;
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
