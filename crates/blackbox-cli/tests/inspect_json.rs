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
    assert_eq!(
        text,
        "header flags=3 created_ns=9223372036854775807\n\
         record offset=16 series=7 t_ns=-9223372036854775808 frame_bytes=20\n\
         tail=incomplete-frame offset=36\n"
    );
    let (status, json) = inspect("wal", &bytes, true);
    assert_eq!(status, 1);
    assert_eq!(
        json,
        concat!(
            "{\"type\":\"header\",\"flags\":3,\"created_ns\":\"9223372036854775807\"}\n",
            "{\"type\":\"record\",\"offset\":16,\"series\":7,\"t_ns\":\"-9223372036854775808\",\"frame_bytes\":20}\n",
            "{\"type\":\"tail\",\"status\":\"incomplete-frame\",\"offset\":36}\n",
        )
    );
}

#[test]
fn segment_json_matches_ordered_text_and_reports_a_stable_error() {
    // Series 8 precedes series 3 on disk. The latter carries i64::MAX.
    let mut bytes: Vec<_> =
        "42 53 45 47 01 00 00 00 f5 ff ff ff ff ff ff ff ff ff ff ff ff ff ff 7f 02 00 00 00 19 6d 9a 2e
         27 e1 11 9f 08 00 00 00 01 00 00 00 a0 00 00 00 40 00 00 00 ff ff ff ff ff ff ff f5 3f f4 00 00
         00 00 00 00 dd 0d f3 d5 03 00 00 00 01 00 00 00 a0 00 00 00 40 00 00 00 7f ff ff ff ff ff ff ff
         3f f4 00 00 00 00 00 00 08 00 00 00 01 00 00 00 f5 ff ff ff ff ff ff ff f5 ff ff ff ff ff ff ff
         20 00 00 00 24 00 00 00 03 00 00 00 01 00 00 00 ff ff ff ff ff ff ff 7f ff ff ff ff ff ff ff 7f
         44 00 00 00 24 00 00 00 68 00 00 00 00 00 00 00 23 89 c8 73 47 45 53 42"
        .split_ascii_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect();
    let (status, text) = inspect("segment", &bytes, false);
    assert_eq!(status, 0);
    assert_eq!(
        text,
        "segment flags=0 min_t_ns=-11 max_t_ns=9223372036854775807 blocks=2 digest=verified\n\
         block series=3 min_t_ns=9223372036854775807 max_t_ns=9223372036854775807 bytes=68..104 samples=1 digest=verified\n\
         block series=8 min_t_ns=-11 max_t_ns=-11 bytes=32..68 samples=1 digest=verified\n"
    );
    let (status, json) = inspect("segment", &bytes, true);
    assert_eq!(status, 0);
    assert_eq!(
        json,
        concat!(
            "{\"type\":\"segment\",\"flags\":0,\"min_t_ns\":\"-11\",\"max_t_ns\":\"9223372036854775807\",\"blocks\":2,\"digest\":\"verified\"}\n",
            "{\"type\":\"block\",\"series\":3,\"min_t_ns\":\"9223372036854775807\",\"max_t_ns\":\"9223372036854775807\",\"start\":68,\"end\":104,\"samples\":1,\"digest\":\"verified\"}\n",
            "{\"type\":\"block\",\"series\":8,\"min_t_ns\":\"-11\",\"max_t_ns\":\"-11\",\"start\":32,\"end\":68,\"samples\":1,\"digest\":\"verified\"}\n",
        )
    );
    bytes[28] ^= 1;
    assert_eq!(inspect("segment", &bytes, false), (1, String::new()));
    assert_eq!(
        inspect("segment", &bytes, true),
        (
            1,
            "{\"type\":\"error\",\"code\":\"header-checksum-mismatch\"}\n".into()
        )
    );
}
