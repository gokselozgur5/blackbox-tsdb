use blackbox_engine::{
    engine::{Engine, EngineError},
    expire::ExpireError,
    head::{Head, RestoreError},
    retention::RetentionPolicy,
    seal::SealError,
};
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

#[test]
fn a_left_over_marker_does_not_outlive_its_name() {
    let store = Store::new("orphan");
    let engine = Engine::new(Head::new(1, 4));
    store.seal(&engine, "a.seg", 1);
    assert_eq!(engine.expire(ALL, 1).unwrap(), 1);
    // As after a stop between the two removals of a cleanup.
    fs::remove_file(store.0.join("a.seg")).unwrap();

    store.seal(&Engine::new(Head::new(1, 4)), "a.seg", 1);

    assert!(!store.0.join("a.seg.retired").exists());
}

#[test]
fn a_retired_image_is_not_published_into_its_own_file_again() {
    let store = Store::new("marked");
    let engine = Engine::new(Head::new(1, 4));
    store.seal(&engine, "a.seg", 1);
    assert_eq!(engine.expire(ALL, 1).unwrap(), 1);
    let fresh = Engine::new(Head::new(1, 4));
    let image = common::image(&[(1, &[(1, 1.0)])]);
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let sample = Sample {
        t_ns: 1,
        value: 1.0,
    };
    fresh.append(&mut wal, SeriesId(1), sample).unwrap();

    let refused = fresh.seal_file(&store.0.join("a.seg"), image);

    assert!(
        matches!(refused, Err(EngineError::Seal(SealError::Collision))),
        "{refused:?}"
    );
}

#[test]
fn a_marker_that_cannot_be_written_retires_nothing() {
    let store = Store::new("unwritable");
    let engine = Engine::new(Head::new(1, 4));
    store.seal(&engine, "a.seg", 1);
    store.seal(&engine, "b.seg", 2);
    // A directory in the staging place of the second marker.
    fs::create_dir(store.0.join("b.seg.retired.tmp")).unwrap();

    let failed = engine.expire(ALL, 2);

    assert!(
        matches!(failed, Err(ExpireError::Mark { .. })),
        "{failed:?}"
    );
    assert!(!store.0.join("a.seg.retired").exists());
    let snapshot = engine.snapshot().unwrap();
    assert_eq!(snapshot.levels().unwrap().len(), 2);
    fs::remove_dir(store.0.join("b.seg.retired.tmp")).unwrap();
    assert_eq!(engine.expire(ALL, 2).unwrap(), 2);
}

/// Recovers from the named files of `store`.
fn recover(store: &Store, names: &[&str]) -> Result<Engine, RestoreError> {
    let sealed = names.iter().map(|name| {
        let path = store.0.join(name);
        let image = fs::read(&path).unwrap();
        (path, image)
    });
    Engine::recover(Head::new(1, 4), sealed.collect(), &mut store.wal())
}

#[test]
fn a_recovered_retired_file_is_queued_for_removal() {
    let store = Store::new("queued");
    let engine = Engine::new(Head::new(1, 4));
    store.seal(&engine, "a.seg", 1);
    assert_eq!(engine.expire(ALL, 1).unwrap(), 1);

    let engine = recover(&store, &["a.seg"]).unwrap();

    assert!(engine.snapshot().unwrap().levels().unwrap().is_empty());
    engine.retry_retired().unwrap();
    assert!(!store.0.join("a.seg").exists());
    assert!(!store.0.join("a.seg.retired").exists());
}

#[test]
fn a_damaged_marker_stops_recovery() {
    let store = Store::new("damaged");
    store.seal(&Engine::new(Head::new(1, 4)), "a.seg", 1);
    fs::write(store.0.join("a.seg.retired"), b"BRT1").unwrap();

    let refused = recover(&store, &["a.seg"]).err();

    assert!(
        matches!(
            refused,
            Some(RestoreError::Marker {
                kind: std::io::ErrorKind::InvalidData,
                ..
            })
        ),
        "{refused:?}"
    );
}
