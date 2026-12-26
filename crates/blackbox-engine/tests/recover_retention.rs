use blackbox_engine::{engine::Engine, head::Head, retention::RetentionPolicy};
use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::fs;

/// Builds a segment holding one sample of series 1.
fn image(t_ns: i64) -> Vec<u8> {
    let series_id = BlockSeries(1);
    let block = encode_block(series_id, &[BlockSample { t_ns, value: 1.0 }]).unwrap();
    let time = t_ns.to_le_bytes();
    let mut bytes = [&b"BSEG\x01\0\0\0"[..], &time, &time, &1u32.to_le_bytes()].concat();
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let entry = DirectoryEntry {
        series_id,
        sample_count: 1,
        min_t_ns: t_ns,
        max_t_ns: t_ns,
        offset: bytes.len() as u32,
        len: block.len() as u32,
    };
    bytes.extend(block);
    let offset = (bytes.len() as u64).to_le_bytes();
    let index = entry.to_bytes();
    let check = crc32c(&index).to_le_bytes();
    [&bytes[..], &index, &offset, &check, b"GESB"].concat()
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
    drop(engine);

    let sealed = vec![(old.clone(), fs::read(&old).unwrap())];
    let engine = Engine::recover(Head::new(1, 4), sealed, &mut open("second.wal")).unwrap();
    let policy = RetentionPolicy {
        max_age_ns: Some(10),
        max_bytes: None,
    };
    assert_eq!(engine.expire(policy, 100).unwrap(), 1);
    let snapshot = engine.snapshot().unwrap();
    assert!(snapshot.scan(SeriesId(1), 0, 100).unwrap().is_empty());
    engine.retry_retired().unwrap();
    assert!(!old.exists());
    fs::remove_dir_all(root).unwrap();
}
