use blackbox_wal::{SeriesId, WalFrame, WalHeader};
use std::fs;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

fn fixture() -> Vec<u8> {
    let header = WalHeader {
        flags: 3,
        created_ns: 42,
    };
    let mut bytes = header.encode().to_vec();
    for series in [7, 9] {
        let frame = WalFrame {
            series: SeriesId(series),
            t_ns: -4,
            payload: &[1, 2],
        };
        bytes.extend(frame.encode(bytes.len() as u64).unwrap());
    }
    bytes
}

fn inspect(bytes: &[u8]) -> Output {
    inspect_path(Some(bytes))
}

fn inspect_path(bytes: Option<&[u8]>) -> Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("blackbox-walview-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("fixture.wal");
    if let Some(bytes) = bytes {
        fs::write(&path, bytes).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_blackbox-cli"))
        .args(["inspect", "wal"])
        .arg(&path)
        .output();
    let after = fs::read(&path);
    fs::remove_dir_all(dir).unwrap();
    match bytes {
        Some(bytes) => assert_eq!(after.unwrap(), bytes),
        None => assert_eq!(after.unwrap_err().kind(), std::io::ErrorKind::NotFound),
    }
    output.unwrap()
}

#[test]
fn reports_clean_records_and_preserves_bytes() {
    let output = inspect(&fixture());
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("header flags=3 created_ns=42\n"));
    assert!(stdout.contains("record offset=16 series=7 t_ns=-4 frame_bytes=20\n"));
    assert!(stdout.contains("record offset=36 series=9 t_ns=-4 frame_bytes=20\n"));
    assert!(stdout.ends_with("tail=clean offset=56\n"));
}

#[test]
fn distinguishes_terminal_checksum_failure_from_mid_log_corruption() {
    for (offset, tail) in [(16, "corrupt"), (36, "checksum-mismatch")] {
        let mut bytes = fixture();
        bytes[offset] ^= 1;
        let output = inspect(&bytes);
        assert_eq!(output.status.code(), Some(1));
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.ends_with(&format!("tail={tail} offset={offset}\n")));
        assert_eq!(stdout.contains("record offset=16 series=7"), offset == 36);
        assert!(!stdout.contains("record offset=36"));
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(&format!("CorruptFrame {{ offset: {offset},")));
    }
}

#[test]
fn reports_truncated_headers_and_frames() {
    let bytes = fixture();
    for (len, tail) in [
        (15, "tail=invalid-header offset=0\n"),
        (37, "tail=incomplete-frame offset=36\n"),
        (55, "tail=incomplete-frame offset=36\n"),
    ] {
        let output = inspect(&bytes[..len]);
        assert_eq!(output.status.code(), Some(1));
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.ends_with(tail));
        assert_eq!(stdout.contains("record offset=16 series=7"), len >= 36);
        assert!(!stdout.contains("record offset=36"));
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains("BoundsViolation"));
    }
}

#[test]
fn a_missing_wal_stays_missing() {
    let output = inspect_path(None);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.starts_with("cannot read "));
    assert!(stderr.contains("fixture.wal"));
}

#[test]
fn invalid_usage_is_reported_on_stderr() {
    let output = Command::new(env!("CARGO_BIN_EXE_blackbox-cli"))
        .args(["inspect", "wal"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.starts_with("Usage: blackbox-cli inspect wal <path>"));
}
