use blackbox_wal::{plan_repair, LockedWal, RecordingIo, RepairError, StorageCall, StorageError};
use std::{fs, fs::OpenOptions, io::Write, path::PathBuf};

const HEADER: [u8; 16] = *b"BWAL\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("blackbox-wal-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn open(&self, bytes: &[u8]) -> RecordingIo<LockedWal> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(self.0.join("wal"))
            .unwrap();
        file.write_all(bytes).unwrap();
        RecordingIo::new(LockedWal::lock(file).unwrap())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn recovery_preserves_short_file_headers() {
    let fixture = Fixture::new("short-header");
    let path = fixture.0.join("wal");
    for len in 1..HEADER.len() {
        let original = &HEADER[..len];
        let mut wal = fixture.open(original);
        let result = plan_repair(&mut wal).and_then(|plan| plan.apply());
        let error = StorageError::BoundsViolation { offset: 0, len: 16 };
        assert_eq!(result, Err(RepairError::InvalidWal(error)));
        let calls = wal.sequence().calls();
        assert_eq!(calls.len(), 1, "prefix {len}");
        assert_eq!(calls[0].call, StorageCall::ReadSnapshot, "prefix {len}");
        drop(wal);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
        fs::remove_file(&path).unwrap();
    }
}

#[test]
fn recovery_removes_an_incomplete_record_after_the_file_header() {
    let fixture = Fixture::new("short-record");
    let mut input = HEADER.to_vec();
    input.push(0);
    let mut wal = fixture.open(&input);
    let result = plan_repair(&mut wal).and_then(|plan| plan.apply());
    assert_eq!(result.unwrap(), HEADER);
    drop(wal);
    assert_eq!(fs::read(fixture.0.join("wal")).unwrap(), HEADER);
}
