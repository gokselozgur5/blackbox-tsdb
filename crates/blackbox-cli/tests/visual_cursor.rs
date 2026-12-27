use blackbox_cli::trace_cursor;
use blackbox_wal::{encode_sample, Sample, SeriesId, WalHeader};
use std::{fs, path::PathBuf};

/// Write a one-file recording holding `(series, t_ns, value)` rows.
fn recording(name: &str) -> (PathBuf, Vec<u8>) {
    let dir = std::env::temp_dir().join(format!("blackbox-cursor-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    let mut bytes = header.encode().to_vec();
    for (series, t_ns, value) in [(1, 10, 1.0), (2, 15, 7.0), (2, 30, 9.0)] {
        let sample = Sample { t_ns, value };
        bytes.extend(encode_sample(SeriesId(series), sample, bytes.len() as u64).unwrap());
    }
    fs::write(dir.join("ingest.wal"), &bytes).unwrap();
    (dir, bytes)
}

fn read(dir: &std::path::Path, series: &[u32], at_ns: i64, max: Option<i64>) -> String {
    let series: Vec<_> = series.iter().copied().map(SeriesId).collect();
    let mut out = Vec::new();
    trace_cursor(dir, &series, at_ns, max, &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn cursor_around_a_slow_change_never_reads_ahead() {
    let (dir, before) = recording("slow");
    for (at_ns, expected) in [
        (14, "series_2 missing - - -\n"),
        (15, "series_2 exact 15 7 0\n"),
        (29, "series_2 held 15 7 14\n"),
        (30, "series_2 exact 30 9 0\n"),
    ] {
        assert_eq!(read(&dir, &[2], at_ns, None), expected, "cursor {at_ns}");
    }
    assert_eq!(fs::read(dir.join("ingest.wal")).unwrap(), before);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stale_missing_and_exact_readings_are_distinct() {
    let (dir, before) = recording("states");
    assert_eq!(read(&dir, &[2], 29, Some(14)), "series_2 held 15 7 14\n");
    assert_eq!(read(&dir, &[2], 29, Some(13)), "series_2 stale - - -\n");
    assert_eq!(
        read(&dir, &[1, 2, 3], 15, None),
        "series_1 held 10 1 5\nseries_2 exact 15 7 0\nseries_3 missing - - -\n"
    );
    assert_eq!(fs::read(dir.join("ingest.wal")).unwrap(), before);
    fs::remove_dir_all(dir).unwrap();
}
