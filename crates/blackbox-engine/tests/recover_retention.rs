use blackbox_engine::{
    compaction::plan_compaction,
    engine::Engine,
    head::{Head, RestoreError},
    replaces::{list_path, read, Replaced},
    retention::RetentionPolicy,
};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{fs, io::ErrorKind, path::PathBuf};

mod common;

/// Builds a segment holding one sample of series 1.
fn image(t_ns: i64) -> Vec<u8> {
    common::image(&[(1, &[(t_ns, 1.0)])])
}

/// An empty directory for one test.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("blackbox-recover-{tag}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    dir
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

#[test]
fn recover_leaves_out_the_inputs_that_an_output_lists() {
    let dir = scratch("listed");
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    let open = |name: &str| {
        let path = dir.join(name);
        fs::write(&path, header.encode()).unwrap();
        let file = fs::OpenOptions::new().read(true).write(true).open(path);
        LockedWal::lock(file.unwrap()).unwrap()
    };
    let [z, a, c] = ["z.seg", "a.seg", "c.seg"].map(|name| dir.join(name));
    let engine = Engine::new(Head::new(1, 4));
    let mut log = open("first.wal");
    let mut wal = WalAppender::open(&mut log).unwrap();
    let sample = Sample {
        t_ns: 2,
        value: 1.0,
    };
    for (level, path) in [&z, &a].into_iter().enumerate() {
        engine.append(&mut wal, SeriesId(1), sample).unwrap();
        engine
            .seal_file_at_level(path, image(2), level as u32)
            .unwrap();
    }
    // The pinned snapshot keeps the inputs on disk.
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let output = common::image(&[(1, &[(2, 1.0), (2, 1.0)])]);
    engine.compact_file(&pinned, &plan, &c, output).unwrap();
    drop((engine, pinned));

    let file = |path: &PathBuf| (path.clone(), fs::read(path).unwrap());
    let sealed = vec![file(&z), file(&a), file(&c)];
    let engine = Engine::recover(Head::new(1, 4), sealed, &mut open("second.wal")).unwrap();
    let snapshot = engine.snapshot().unwrap();
    assert_eq!(snapshot.scan(SeriesId(1), 0, 9).unwrap(), [sample, sample]);
    engine.retry_retired().unwrap();
    assert!(!z.exists() && !a.exists() && c.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn recover_keeps_an_output_that_its_own_list_names() {
    let dir = scratch("own-list");
    let segment = dir.join("a.seg");
    fs::write(&segment, image(2)).unwrap();
    // The list format of `replaces`, with the output as its only entry.
    let described = [
        (image(2).len() as u64).to_le_bytes().as_slice(),
        &crc32c(&image(2)).to_le_bytes(),
    ]
    .concat();
    let mut list = [b"BRP1".as_slice(), &described, &described].concat();
    list.extend(5u16.to_le_bytes());
    list.extend(b"a.seg");
    list.extend(crc32c(&list).to_le_bytes());
    fs::write(list_path(&segment), list).unwrap();
    let entry = Replaced::new(&segment, &image(2));
    assert_eq!(read(&segment, &image(2)).unwrap(), [entry]);

    let log = dir.join("head.wal");
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    fs::write(&log, header.encode()).unwrap();
    let file = fs::OpenOptions::new().read(true).write(true).open(log);
    let mut log = LockedWal::lock(file.unwrap()).unwrap();
    let sealed = vec![(segment.clone(), image(2))];
    let engine = Engine::recover(Head::new(1, 4), sealed, &mut log).unwrap();
    let snapshot = engine.snapshot().unwrap();
    assert_eq!(snapshot.scan(SeriesId(1), 0, 9).unwrap().len(), 1);
    engine.retry_retired().unwrap();
    assert!(segment.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn recover_refuses_a_damaged_replaces_list() {
    let dir = scratch("damaged-list");
    let segment = dir.join("a.seg");
    fs::write(list_path(&segment), b"not a list").unwrap();
    let log = dir.join("head.wal");
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    fs::write(&log, header.encode()).unwrap();
    let file = fs::OpenOptions::new().read(true).write(true).open(log);
    let mut log = LockedWal::lock(file.unwrap()).unwrap();
    let sealed = vec![(segment.clone(), image(2))];
    let refused = Engine::recover(Head::new(1, 4), sealed, &mut log).err();
    let expected = RestoreError::Replaces {
        path: segment,
        kind: ErrorKind::InvalidData,
    };
    assert_eq!(refused, Some(expected));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn recover_keeps_the_later_of_two_outputs_that_name_each_other() {
    let dir = scratch("cycle");
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    let open = |name: &str| {
        let path = dir.join(name);
        fs::write(&path, header.encode()).unwrap();
        let file = fs::OpenOptions::new().read(true).write(true).open(path);
        LockedWal::lock(file.unwrap()).unwrap()
    };
    let engine = Engine::new(Head::default());
    let mut log = open("first.wal");
    let mut wal = WalAppender::open(&mut log).unwrap();
    let (kept, gone) = ([(5, 1.0)].as_slice(), [(1, 2.0), (9, 3.0)].as_slice());
    // One series per input: a series takes its timestamps only in order.
    for (series, level, samples) in [(3, 3, kept), (4, 2, gone), (5, 4, gone), (6, 5, gone)] {
        for &(t_ns, value) in samples {
            let sample = Sample { t_ns, value };
            engine.append(&mut wal, SeriesId(series), sample).unwrap();
        }
        let path = dir.join(format!("x{series}.seg"));
        let image = common::image(&[(series, samples)]);
        engine.seal_file_at_level(&path, image, level).unwrap();
    }
    engine.delete_range(1, 1).unwrap();
    engine.delete_range(9, 9).unwrap();
    let same = common::image(&[(3, kept)]);
    // The second c.seg has the name and the image that the list of d.seg names.
    for (source, name) in [(2, "c.seg"), (3, "d.seg"), (4, "c.seg")] {
        engine.retry_retired().unwrap();
        let basis = engine.snapshot().unwrap();
        let inventory = basis.levels().unwrap();
        let plan = plan_compaction(&inventory, source, u64::MAX);
        let (plan, output) = (plan.unwrap().unwrap(), dir.join(name));
        engine
            .compact_file(&basis, &plan, &output, same.clone())
            .unwrap();
    }
    drop(engine);

    let [c, d, x] = ["c.seg", "d.seg", "x6.seg"].map(|name| dir.join(name));
    let file = |path: &PathBuf| (path.clone(), fs::read(path).unwrap());
    let sealed = vec![file(&c), file(&d), file(&x)];
    let engine = Engine::recover(Head::default(), sealed, &mut open("second.wal")).unwrap();
    let snapshot = engine.snapshot().unwrap();
    assert_eq!(snapshot.scan(SeriesId(3), 0, 9).unwrap().len(), 1);
    assert_eq!(snapshot.scan(SeriesId(6), 0, 9).unwrap(), []);
    engine.retry_retired().unwrap();
    assert!(c.exists() && !d.exists() && !x.exists());
    fs::remove_dir_all(dir).unwrap();
}
