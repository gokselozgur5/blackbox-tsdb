use blackbox_engine::{engine::Engine, head::Head, retention::RetentionPolicy};
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{fs, path::Path};

mod common;

fn open_log(path: &Path) -> LockedWal {
    let file = fs::OpenOptions::new().read(true).write(true).open(path);
    LockedWal::lock(file.unwrap()).unwrap()
}

#[test]
fn a_retired_file_does_not_return_after_repeated_recovery() {
    let root = std::env::temp_dir().join(format!("blackbox-restart-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let log_path = root.join("head.wal");
    let (flags, created_ns) = (0, 0);
    fs::write(&log_path, WalHeader { flags, created_ns }.encode()).unwrap();
    let engine = Engine::new(Head::new(1, 4));
    let mut log = open_log(&log_path);
    let mut wal = WalAppender::open(&mut log).unwrap();
    for (name, t_ns) in [("a.seg", 1), ("b.seg", 2)] {
        let sample = Sample { t_ns, value: 1.0 };
        engine.append(&mut wal, SeriesId(1), sample).unwrap();
        let image = common::image(&[(1, &[(t_ns, 1.0)])]);
        engine
            .seal_file_checkpointed(&mut wal, &root.join(name), image)
            .unwrap();
    }
    let held = engine.snapshot().unwrap();
    let policy = RetentionPolicy {
        max_age_ns: Some(0),
        max_bytes: None,
    };
    assert_eq!(engine.expire(policy, 2).unwrap(), 1);
    drop((held, engine, log));

    for attempt in ["first", "second"] {
        let sealed = ["a.seg", "b.seg"].map(|name| root.join(name));
        let sealed = sealed.map(|path| (path.clone(), fs::read(path).unwrap()));
        let mut log = open_log(&log_path);
        let engine = Engine::recover(Head::new(1, 4), sealed.into(), &mut log).unwrap();
        let snapshot = engine.snapshot().unwrap();
        let got = snapshot.scan(SeriesId(1), 0, 10).unwrap();
        let got: Vec<_> = got.iter().map(|sample| sample.t_ns).collect();
        assert_eq!(got, [2], "{attempt} recovery");
    }
    fs::remove_dir_all(root).unwrap();
}
