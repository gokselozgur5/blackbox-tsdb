use blackbox_engine::{engine::Engine, head::Head, retention::RetentionPolicy};
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::fs;

mod common;

/// Builds a segment holding one sample of series 1.
fn image(t_ns: i64) -> Vec<u8> {
    common::image(&[(1, &[(t_ns, 1.0)])])
}

#[test]
fn a_recovered_segment_expires_with_its_file() {
    let root = std::env::temp_dir().join(format!("blackbox-recover-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    let open = |name: &str| {
        let path = root.join(name);
        fs::write(&path, header.encode()).unwrap();
        let file = fs::OpenOptions::new().read(true).write(true).open(path);
        LockedWal::lock(file.unwrap()).unwrap()
    };
    let old = root.join("old.seg");
    let engine = Engine::new(Head::new(1, 4));
    let mut log = open("first.wal");
    let mut wal = WalAppender::open(&mut log).unwrap();
    let sample = Sample {
        t_ns: 1,
        value: 1.0,
    };
    engine.append(&mut wal, SeriesId(1), sample).unwrap();
    engine.seal_file(&old, image(1)).unwrap();
    let kept = root.join("kept.seg");
    let later = Sample {
        t_ns: 100,
        ..sample
    };
    engine.append(&mut wal, SeriesId(1), later).unwrap();
    engine.seal_file(&kept, image(100)).unwrap();
    drop(engine);

    let read = |path: &std::path::PathBuf| (path.clone(), fs::read(path).unwrap());
    let sealed = vec![read(&old), read(&kept)];
    let engine = Engine::recover(Head::new(1, 4), sealed, &mut open("second.wal")).unwrap();
    let policy = RetentionPolicy {
        max_age_ns: Some(10),
        max_bytes: None,
    };
    assert_eq!(engine.expire(policy, 100).unwrap(), 1);
    let snapshot = engine.snapshot().unwrap();
    assert_eq!(snapshot.scan(SeriesId(1), 0, 100).unwrap(), [later]);
    engine.retry_retired().unwrap();
    assert!(!old.exists());
    assert!(kept.exists());
    fs::remove_dir_all(root).unwrap();
}
