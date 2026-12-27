//! The records that an engine still counts for the log in use.

use blackbox_engine::{engine::Engine, head::Head, seal::FileSeal};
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
