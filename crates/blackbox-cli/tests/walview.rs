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
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("blackbox-walview-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("fixture.wal");
    fs::write(&path, bytes).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_blackbox-cli"))
        .args(["inspect", "wal"])
        .arg(&path)
        .output();
    let after = fs::read(&path);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(after.unwrap(), bytes);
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
