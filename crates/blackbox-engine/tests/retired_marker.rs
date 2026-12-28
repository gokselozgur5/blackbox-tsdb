use blackbox_engine::{engine::Engine, head::Head, retention::RetentionPolicy};
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{fs, path::PathBuf};

mod common;

const ALL: RetentionPolicy = RetentionPolicy {
    max_age_ns: None,
    max_bytes: Some(0),
};

/// A disposable directory with an empty log.
struct Store(PathBuf);

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Store {
    fn new(name: &str) -> Self {
        let dir = format!("blackbox-retired-{}-{name}", std::process::id());
        let store = Self(std::env::temp_dir().join(dir));
        fs::create_dir(&store.0).unwrap();
        let (flags, created_ns) = (0, 0);
        let header = WalHeader { flags, created_ns };
        fs::write(store.0.join("log.wal"), header.encode()).unwrap();
        store
    }

    fn wal(&self) -> LockedWal {
        let mut options = fs::OpenOptions::new();
        let file = options.read(true).write(true).open(self.0.join("log.wal"));
        LockedWal::lock(file.unwrap()).unwrap()
    }

    /// Appends one sample at `t_ns` and seals it into `name`.
    fn seal(&self, engine: &Engine, name: &str, t_ns: i64) {
        let mut file = self.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        let sample = Sample { t_ns, value: 1.0 };
        engine.append(&mut wal, SeriesId(1), sample).unwrap();
        let image = common::image(&[(1, &[(t_ns, 1.0)])]);
        engine.seal_file(&self.0.join(name), image).unwrap();
    }
}

#[test]
fn cleanup_removes_the_marker_after_the_file() {
    let store = Store::new("cleanup");
    let engine = Engine::new(Head::new(1, 4));
    store.seal(&engine, "a.seg", 1);
    assert_eq!(engine.expire(ALL, 1).unwrap(), 1);
    assert!(store.0.join("a.seg.retired").exists());
    engine.retry_retired().unwrap();
    assert!(!store.0.join("a.seg").exists());
    assert!(!store.0.join("a.seg.retired").exists());
}
