mod common;

use blackbox_engine::{
    compaction::plan_compaction,
    engine::{Engine, PinReport},
    retention::RetentionPolicy,
};
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{fs, path::Path};

fn seal(engine: &Engine, wal: &Path, path: &Path, block: &[(i64, f64)]) -> u64 {
    seal_at(engine, wal, path, block, 0)
}

fn seal_at(engine: &Engine, wal: &Path, path: &Path, block: &[(i64, f64)], level: u32) -> u64 {
    let file = fs::OpenOptions::new().read(true).write(true).open(wal);
    let mut backend = LockedWal::lock(file.unwrap()).unwrap();
    let mut appender = WalAppender::open(&mut backend).unwrap();
    for &(t_ns, value) in block {
        let sample = Sample { t_ns, value };
        engine.append(&mut appender, SeriesId(1), sample).unwrap();
    }
    let image = common::image(&[(1, block)]);
    let len = image.len() as u64;
    engine.seal_file_at_level(path, image, level).unwrap();
    len
}

fn report(pinned_bytes: u64, eligible_bytes: u64, retained_bytes: u64) -> PinReport {
    PinReport {
        pinned_bytes,
        eligible_bytes,
        retained_bytes,
    }
}

#[test]
fn reports_bytes_through_pin_release_and_removal() {
    let dir = std::env::temp_dir().join(format!("blackbox-pin-budget-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let wal = dir.join("head.wal");
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    fs::write(&wal, header.encode()).unwrap();
    let (a, b) = (dir.join("a.seg"), dir.join("b.seg"));
    let engine = Engine::new(Default::default());
    let a_len = seal(&engine, &wal, &a, &[(1, 1.0), (1, 2.0)]);
    let b_len = seal(&engine, &wal, &b, &[(2, 3.0)]);
    assert_ne!(a_len, b_len);
    let snapshot = engine.snapshot().unwrap();
    let policy = RetentionPolicy {
        max_age_ns: Some(0),
        max_bytes: None,
    };
    assert_eq!(engine.expire(policy, 2).unwrap(), 1);
    assert_eq!(engine.pin_report().unwrap(), report(a_len, 0, b_len));

    drop(snapshot);
    assert_eq!(engine.pin_report().unwrap(), report(0, a_len, b_len));

    engine.retry_retired().unwrap();
    assert_eq!(engine.pin_report().unwrap(), report(0, 0, b_len));
    assert!(!a.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn compaction_inputs_are_reported_until_cleanup() {
    let dir = std::env::temp_dir().join(format!("blackbox-pin-compact-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let wal = dir.join("head.wal");
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    fs::write(&wal, header.encode()).unwrap();
    let engine = Engine::new(Default::default());
    let z_len = seal(&engine, &wal, &dir.join("z.seg"), &[(2, 1.0), (2, 3.0)]);
    let a_len = seal_at(&engine, &wal, &dir.join("a.seg"), &[(2, 4.0)], 1);
    let snapshot = engine.snapshot().unwrap();
    let inventory = snapshot.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let image = common::image(&[(1, &[(2, 1.0), (2, 3.0), (2, 4.0)])]);
    let o_len = image.len() as u64;
    engine
        .compact_file(&snapshot, &plan, &dir.join("o.seg"), image)
        .unwrap();
    let inputs = z_len + a_len;
    assert_eq!(engine.pin_report().unwrap(), report(inputs, 0, o_len));

    drop(snapshot);
    assert_eq!(engine.pin_report().unwrap(), report(0, inputs, o_len));

    engine.retry_retired().unwrap();
    assert_eq!(engine.pin_report().unwrap(), report(0, 0, o_len));
    fs::remove_dir_all(dir).unwrap();
}
