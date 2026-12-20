use blackbox_wal::{
    AppendIo, CallResult, InjectedFault, LockedWal, RecordingIo, RepairIo, ReplayIo, StorageCall,
};
use std::{
    fs::{self, OpenOptions},
    io::ErrorKind,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("blackbox-wal-fs-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => {
                    OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(dir.join("wal"))
                        .unwrap();
                    return Self(dir);
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => panic!("cannot create filesystem fixture: {error}"),
            }
        }
    }

    fn lock(&self) -> LockedWal {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.0.join("wal"))
            .unwrap();
        LockedWal::lock(file).unwrap()
    }

    fn bytes(&self) -> Vec<u8> {
        fs::read(self.0.join("wal")).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn captures_writes_flushes_and_partial_failures_against_a_disposable_filesystem() {
    let fixture = Fixture::new();
    let mut wal = RecordingIo::new(fixture.lock());
    wal.inject(2, InjectedFault::ShortWrite { written: 3 });
    wal.inject(
        4,
        InjectedFault::Fail {
            kind: ErrorKind::Other,
        },
    );
    assert_eq!(wal.write_at_end(b"abcd").unwrap(), 4);
    wal.sync().unwrap();
    assert_eq!(wal.write_at_end(b"efghij").unwrap(), 3);
    assert_eq!(wal.write_at_end(b"hij").unwrap(), 3);
    assert_eq!(wal.sync().unwrap_err().kind(), ErrorKind::Other);
    let original = fixture.bytes();
    let sequence = wal.sequence().clone();
    let calls = sequence.calls();
    assert_eq!(calls[0].result, CallResult::Wrote(4));
    assert_eq!(calls[1].call, StorageCall::Sync);
    assert_eq!(calls[2].result, CallResult::Wrote(3));
    assert_eq!(calls[4].result, CallResult::Failed(ErrorKind::Other));
    assert_eq!(original, b"abcdefghij");
    drop(wal);

    let replay_fixture = Fixture::new();
    let mut replay = ReplayIo::new(replay_fixture.lock(), sequence);
    assert_eq!(replay.write_at_end(b"abcd").unwrap(), 4);
    replay.sync().unwrap();
    assert_eq!(replay.write_at_end(b"efghij").unwrap(), 3);
    assert_eq!(replay.write_at_end(b"hij").unwrap(), 3);
    assert_eq!(replay.sync().unwrap_err().kind(), ErrorKind::Other);
    assert_eq!(replay.index(), 5);
    drop(replay);
    assert_eq!(replay_fixture.bytes(), original);
}

#[test]
fn detects_a_changed_operation_order_instead_of_injecting_an_unrelated_fault() {
    let fixture = Fixture::new();
    let mut wal = RecordingIo::new(fixture.lock());
    wal.inject(
        1,
        InjectedFault::Fail {
            kind: ErrorKind::Other,
        },
    );
    assert_eq!(wal.write_at_end(b"aa").unwrap(), 2);
    assert_eq!(wal.sync().unwrap_err().kind(), ErrorKind::Other);
    let sequence = wal.sequence().clone();
    drop(wal);

    let replay_fixture = Fixture::new();
    let mut replay = ReplayIo::new(replay_fixture.lock(), sequence);
    assert_eq!(replay.write_at_end(b"aa").unwrap(), 2);
    let error = replay.write_at_end(b"bb").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(replay.index(), 1);
    drop(replay);
    assert_eq!(replay_fixture.bytes(), b"aa");
}
