use blackbox_wal::{AppendIo, RepairIo, SealMark, SeriesId, WalAppender, WalFrame, WalHeader};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{fs, io};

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

struct Memory(Vec<u8>);

impl RepairIo for Memory {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }
    fn truncate(&mut self, _: u64) -> io::Result<()> {
        unreachable!()
    }
    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl AppendIo for Memory {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

#[test]
fn labels_seal_marks() {
    let header = WalHeader {
        flags: 0,
        created_ns: 1,
    };
    let mut log = Memory(header.encode().to_vec());
    let sample = WalFrame {
        series: SeriesId(1),
        t_ns: 100,
        payload: &[0; 8],
    };
    log.0.extend(sample.encode(16).unwrap());
    let begin = SealMark::begin(4, 0xdeadbeef, b"g1.seg").unwrap();
    let mut wal = WalAppender::open(&mut log).unwrap();
    wal.append_mark(&begin).unwrap();
    wal.append_mark(&begin.committed()).unwrap();
    let stdout = String::from_utf8(inspect(&log.0).stdout).unwrap();
    assert!(stdout.contains(
        "record offset=16 series=1 t_ns=100 frame_bytes=26\n\
         mark offset=42 kind=begin image_len=4 image_crc=3735928559 name=g1.seg frame_bytes=44\n\
         mark offset=86 kind=committed image_len=4 image_crc=3735928559 name= frame_bytes=38\n\
         tail=clean offset=124\n"
    ));
    let mut json = Vec::new();
    blackbox_cli::inspect_wal_json(&log.0, &mut json).unwrap();
    let json = String::from_utf8(json).unwrap();
    assert!(json.contains(concat!(
        r#"{"type":"mark","offset":42,"kind":"begin","image_len":"4","#,
        r#""image_crc":3735928559,"name":"g1.seg","frame_bytes":44}"#
    )));
    assert!(json.contains(r#""offset":86,"kind":"committed""#));
}

#[test]
fn escapes_seal_mark_names() {
    let header = WalHeader {
        flags: 0,
        created_ns: 1,
    };
    let mut log = Memory(header.encode().to_vec());
    let begin = SealMark::begin(1, 2, b"a\"\\\n.seg").unwrap();
    let mut wal = WalAppender::open(&mut log).unwrap();
    wal.append_mark(&begin).unwrap();
    let stdout = String::from_utf8(inspect(&log.0).stdout).unwrap();
    assert!(stdout.contains(r#" name=a\"\\\n.seg frame_bytes="#));
    let mut json = Vec::new();
    blackbox_cli::inspect_wal_json(&log.0, &mut json).unwrap();
    let json = String::from_utf8(json).unwrap();
    assert!(json.contains(r#""name":"a\"\\\u000a.seg","#));
}
