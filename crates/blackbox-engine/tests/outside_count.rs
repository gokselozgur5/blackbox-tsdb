//! The records that an engine still counts for the log in use.

use blackbox_engine::{
    engine::{Engine, EngineError},
    head::Head,
    seal::FileSeal,
};
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{fs, path::PathBuf};

mod common;

const ONE: SeriesId = SeriesId(1);

/// A segment image holding one sample of series 1 at each time.
fn image(times: &[i64]) -> Vec<u8> {
    let pairs: Vec<_> = times.iter().map(|&t_ns| (t_ns, 1.0)).collect();
    common::image(&[(1, &pairs)])
}

fn append(engine: &Engine, wal: &mut WalAppender<'_, LockedWal>, times: &[i64]) {
    for &t_ns in times {
        let sample = Sample { t_ns, value: 1.0 };
        engine.append(wal, ONE, sample).unwrap();
    }
}

/// A disposable directory with an empty log.
struct Store(PathBuf);

impl Store {
    fn new(name: &str) -> Self {
        let dir = format!("blackbox-outside-{}-{name}", std::process::id());
        let store = Self(std::env::temp_dir().join(dir));
        fs::create_dir(&store.0).unwrap();
        store.rotate(0);
        store
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn wal(&self) -> LockedWal {
        let mut options = fs::OpenOptions::new();
        let file = options.read(true).write(true).open(self.file("log.wal"));
        LockedWal::lock(file.unwrap()).unwrap()
    }

    /// Replaces the log with an empty one.
    fn rotate(&self, created_ns: i64) {
        let header = WalHeader {
            flags: 0,
            created_ns,
        };
        fs::write(self.file("log.wal"), header.encode()).unwrap();
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Seals `times` with marks and expects the log to be refused untouched.
fn assert_refused(
    store: &Store,
    engine: &Engine,
    wal: &mut WalAppender<'_, LockedWal>,
    times: &[i64],
    logged: usize,
) {
    let before = fs::read(store.file("log.wal")).unwrap();
    let path = store.file("b.seg");
    let result = engine.seal_file_checkpointed(wal, &path, image(times));
    let sealed = times.len();
    assert!(
        matches!(result, Err(EngineError::UnsealedRecords { logged: l, sealed: s }) if (l, s) == (logged, sealed)),
        "{result:?}"
    );
    assert_eq!(fs::read(store.file("log.wal")).unwrap(), before);
    assert!(!path.exists());
}

#[test]
fn an_unmarked_seal_through_a_caller_storage_stays_counted() {
    let store = Store::new("storage");
    let engine = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    append(&engine, &mut wal, &[100]);
    let mut storage = FileSeal::new(store.file("a.seg"));
    engine.seal(&mut storage, image(&[100])).unwrap();
    append(&engine, &mut wal, &[101]);
    let path = store.file("b.seg");
    engine
        .seal_file_checkpointed(&mut wal, &path, image(&[101]))
        .unwrap();
}

#[test]
fn a_shorter_log_forgets_records_sealed_without_marks() {
    let store = Store::new("shorter");
    let a = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    append(&a, &mut wal, &[100, 101]);
    a.seal_file(&store.file("a.seg"), image(&[100, 101]))
        .unwrap();
    drop(wal);
    drop(file);
    store.rotate(0);
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    append(&Engine::new(Head::new(2, 8)), &mut wal, &[102]);
    append(&a, &mut wal, &[103]);
    assert_refused(&store, &a, &mut wal, &[103], 2);
}

#[test]
fn a_rotation_first_seen_by_the_checkpointed_seal_forgets_the_count() {
    let store = Store::new("rotation");
    let a = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    append(&a, &mut wal, &[100]);
    a.seal_file(&store.file("a.seg"), image(&[100])).unwrap();
    append(&a, &mut wal, &[101, 102, 103]);
    drop(wal);
    drop(file);
    store.rotate(7);
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let b = Engine::new(Head::new(2, 8));
    append(&b, &mut wal, &[201, 202, 203, 204]);
    assert_refused(&store, &a, &mut wal, &[101, 102, 103], 4);
}

#[test]
fn a_log_shorter_by_an_open_mark_forgets_the_count() {
    let store = Store::new("mark");
    let a = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    append(&a, &mut wal, &[100]);
    a.seal_file(&store.file("a.seg"), image(&[100])).unwrap();
    append(&a, &mut wal, &[101]);
    // A directory in place of the staging file fails the seal after its mark.
    fs::create_dir(store.file("b.seg.tmp")).unwrap();
    let path = store.file("b.seg");
    let failed = a.seal_file_checkpointed(&mut wal, &path, image(&[101]));
    assert!(matches!(failed, Err(EngineError::Seal(_))), "{failed:?}");
    fs::remove_dir(store.file("b.seg.tmp")).unwrap();
    drop(wal);
    drop(file);
    store.rotate(0);
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    append(&Engine::new(Head::new(2, 8)), &mut wal, &[201, 202]);
    assert_refused(&store, &a, &mut wal, &[101], 2);
}
