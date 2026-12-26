use blackbox_cli::trace_envelope;
use blackbox_wal::{encode_sample, Sample, SeriesId, WalHeader};
use std::{fs, path::PathBuf};

/// Write a one-file recording holding `(t_ns, value)` rows of series 3.
fn recording(name: &str, rows: &[(i64, f64)]) -> (PathBuf, Vec<u8>) {
    let dir = std::env::temp_dir().join(format!("blackbox-envelope-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    let mut bytes = header.encode().to_vec();
    for &(t_ns, value) in rows {
        let sample = Sample { t_ns, value };
        bytes.extend(encode_sample(SeriesId(3), sample, bytes.len() as u64).unwrap());
    }
    fs::write(dir.join("ingest.wal"), &bytes).unwrap();
    (dir, bytes)
}

#[test]
fn single_sample_peaks_survive_a_narrow_view() {
    let mut rows: Vec<_> = (0..10).map(|t| (t, 0.0)).collect();
    rows[5].1 = 9.0;
    rows[6].1 = -9.0;
    // Distinct edge values show that both edge samples are included.
    rows[0].1 = 1.0;
    rows[9].1 = -1.0;
    let (dir, before) = recording("peaks", &rows);
    let envelope = trace_envelope(&dir, SeriesId(3), 0, 9, 3).unwrap();
    assert_eq!(
        envelope,
        [Some((0.0, 1.0)), Some((-9.0, 9.0)), Some((-1.0, 0.0))]
    );
    assert_eq!(fs::read(dir.join("ingest.wal")).unwrap(), before);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn missing_intervals_stay_blank_across_resizes() {
    let rows = [(0, 1.0), (1, 2.0), (8, 3.0), (9, 4.0)];
    let (dir, before) = recording("gaps", &rows);
    let view = |columns| trace_envelope(&dir, SeriesId(3), 0, 9, columns).unwrap();
    let five = [Some((1.0, 2.0)), None, None, None, Some((3.0, 4.0))];
    assert_eq!(view(5), five);
    assert_eq!(view(2), [Some((1.0, 2.0)), Some((3.0, 4.0))]);
    assert_eq!(view(5), five);
    assert!(view(0).is_empty());
    assert_eq!(fs::read(dir.join("ingest.wal")).unwrap(), before);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_whole_timestamp_range_keeps_both_edges() {
    let (dir, _) = recording("extremes", &[(i64::MIN, 1.0), (i64::MAX, 2.0)]);
    let envelope = trace_envelope(&dir, SeriesId(3), i64::MIN, i64::MAX, 3).unwrap();
    assert_eq!(envelope, [Some((1.0, 1.0)), None, Some((2.0, 2.0))]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_nan_sample_makes_its_slice_nan_in_either_order() {
    let nan = f64::NAN;
    let rows = [(0, nan), (1, 2.0), (5, 1.0), (6, nan), (8, 3.0), (9, 4.0)];
    let (dir, _) = recording("nan", &rows);
    let envelope = trace_envelope(&dir, SeriesId(3), 0, 9, 3).unwrap();
    for slice in &envelope[..2] {
        let (low, high) = slice.unwrap();
        assert!(low.is_nan() && high.is_nan(), "{envelope:?}");
    }
    assert_eq!(envelope[2], Some((3.0, 4.0)));
    fs::remove_dir_all(dir).unwrap();
}
