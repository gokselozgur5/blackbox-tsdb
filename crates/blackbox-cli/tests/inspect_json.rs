use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use blackbox_wal::{SeriesId, WalFrame, WalHeader};

fn inspect(format: &str, bytes: &[u8], json: bool) -> (i32, String) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("blackbox-inspect-json-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("image");
    fs::write(&path, bytes).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_blackbox-cli"));
    command.args(["inspect", format]).arg(&path);
    if json {
        command.arg("--json");
    }
    let result = command.output();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::remove_dir_all(dir).unwrap();
    let output = result.unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    (output.status.code().unwrap(), stdout)
}

#[test]
fn wal_json_preserves_wide_timestamps_and_a_damaged_tail() {
    let header = WalHeader {
        flags: 3,
        created_ns: i64::MAX,
    };
    let frame = WalFrame {
        series: SeriesId(7),
        t_ns: i64::MIN,
        payload: &[1, 2],
    };
    let mut bytes = header.encode().to_vec();
    bytes.extend(frame.encode(16).unwrap());
    bytes.push(0);
    let (status, text) = inspect("wal", &bytes, false);
    assert_eq!(status, 1);
    assert!(text.ends_with("tail=incomplete-frame offset=36\n"));
    let (status, json) = inspect("wal", &bytes, true);
    assert_eq!(status, 1);
    assert!(json.contains("\"created_ns\":\"9223372036854775807\""));
    assert!(json.contains("\"t_ns\":\"-9223372036854775808\""));
    assert!(json.contains("\"status\":\"incomplete-frame\",\"offset\":36"));
}
