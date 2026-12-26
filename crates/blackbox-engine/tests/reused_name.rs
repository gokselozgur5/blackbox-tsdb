use blackbox_engine::{
    engine::{Engine, EngineError},
    head::Head,
    retention::RetentionPolicy,
    seal::SealError,
};
use blackbox_segment::{blocks, directory::DirectoryEntry, footer::SegmentView};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{fs, path::PathBuf};

const ONE: SeriesId = SeriesId(1);
const SAMPLE: Sample = Sample {
    t_ns: 100,
    value: 1.0,
};

/// Pairs of names that some filesystems treat as one file.
const SPELLINGS: [(&str, &str); 3] = [
    ("\u{e9}.seg", "e\u{301}.seg"),
    ("a\u{3c3}.seg", "a\u{3c2}.seg"),
    ("\u{df}.seg", "ss.seg"),
];

/// A disposable directory with an empty log.
struct Store(PathBuf);

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Store {
    fn new(name: &str) -> Self {
        let dir = format!("blackbox-reused-name-{}-{name}", std::process::id());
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

    fn recover(&self, names: &[&str]) -> Engine {
        let sealed = names.iter().map(|name| {
            let path = self.0.join(name);
            let image = fs::read(&path).unwrap();
            (path, image)
        });
        Engine::recover(Head::new(2, 8), sealed.collect(), &mut self.wal()).unwrap()
    }
}

/// A segment image holding one sample of series 1 at each time.
fn image(times: &[i64]) -> Vec<u8> {
    let series_id = blocks::SeriesId(1);
    let samples = times
        .iter()
        .map(|&t_ns| blocks::Sample { t_ns, value: 1.0 });
    let block = blocks::encode_block(series_id, &samples.collect::<Vec<_>>()).unwrap();
    let (min_t_ns, max_t_ns) = (times[0], times[times.len() - 1]);
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend(min_t_ns.to_le_bytes());
    bytes.extend(max_t_ns.to_le_bytes());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let (offset, len) = (bytes.len() as u32, block.len() as u32);
    let entry = DirectoryEntry {
        series_id,
        sample_count: times.len() as u32,
        min_t_ns,
        max_t_ns,
        offset,
        len,
    };
    bytes.extend(block);
    let start = bytes.len() as u64;
    bytes.extend(entry.to_bytes());
    bytes.extend(start.to_le_bytes());
    bytes.extend(crc32c(&entry.to_bytes()).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

#[test]
fn the_built_image_is_a_readable_segment() {
    let image = image(&[100]);
    let segment = SegmentView::open(&image).unwrap();
    assert_eq!(segment.directory().entries()[0].sample_count, 1);
}

/// Appends [SAMPLE] and seals the head, which holds only it, into `name`.
fn append_and_seal(engine: &Engine, store: &Store, name: &str) -> Result<(), EngineError> {
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, SAMPLE).unwrap();
    seal(engine, &mut wal, store, name)
}

fn seal(
    engine: &Engine,
    wal: &mut WalAppender<'_, LockedWal>,
    store: &Store,
    name: &str,
) -> Result<(), EngineError> {
    engine.seal_file_checkpointed(wal, &store.0.join(name), image(&[SAMPLE.t_ns]))
}

fn count(engine: &Engine) -> usize {
    let view = engine.snapshot().unwrap();
    view.scan(ONE, i64::MIN, i64::MAX).unwrap().len()
}

#[test]
fn a_new_name_seals_after_a_restart() {
    let store = Store::new("new");
    append_and_seal(&store.recover(&[]), &store, "g1.seg").unwrap();
    let engine = store.recover(&["g1.seg"]);
    append_and_seal(&engine, &store, "g2.seg").unwrap();
    assert_eq!(count(&store.recover(&["g1.seg", "g2.seg"])), 2);
}

#[test]
fn a_name_used_before_a_restart_is_refused() {
    let store = Store::new("used");
    append_and_seal(&store.recover(&[]), &store, "g1.seg").unwrap();
    let engine = store.recover(&["g1.seg"]);
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, SAMPLE).unwrap();
    let log = fs::read(store.0.join("log.wal")).unwrap();

    let refused = seal(&engine, &mut wal, &store, "g1.seg");

    assert!(
        matches!(refused, Err(EngineError::Seal(SealError::Collision))),
        "{refused:?}"
    );
    assert_eq!(fs::read(store.0.join("log.wal")).unwrap(), log);
    assert_eq!(fs::read_dir(&store.0).unwrap().count(), 2);
    seal(&engine, &mut wal, &store, "g2.seg").unwrap();
    drop(file);
    assert_eq!(count(&store.recover(&["g1.seg", "g2.seg"])), 2);
}

/// Appends again, then expects `publish` to be refused with nothing written.
fn assert_refused(
    engine: &Engine,
    store: &Store,
    publish: impl FnOnce(&mut WalAppender<'_, LockedWal>) -> Result<(), EngineError>,
) {
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, SAMPLE).unwrap();
    let log = fs::read(store.0.join("log.wal")).unwrap();
    let files = fs::read_dir(&store.0).unwrap().count();

    let refused = publish(&mut wal);

    assert!(
        matches!(refused, Err(EngineError::Seal(SealError::Collision))),
        "{refused:?}"
    );
    assert_eq!(fs::read(store.0.join("log.wal")).unwrap(), log);
    assert_eq!(fs::read_dir(&store.0).unwrap().count(), files);
}

#[test]
fn a_published_name_in_another_case_is_refused() {
    let store = Store::new("published-case");
    let engine = store.recover(&[]);
    append_and_seal(&engine, &store, "g1.seg").unwrap();
    assert_refused(&engine, &store, |wal| seal(&engine, wal, &store, "G1.seg"));
}

#[test]
fn a_recovered_name_in_another_case_is_refused() {
    let store = Store::new("recovered-case");
    append_and_seal(&store.recover(&[]), &store, "g1.seg").unwrap();
    let engine = store.recover(&["g1.seg"]);
    let alias = store.0.join("G1.seg");
    assert_refused(&engine, &store, |_| {
        engine.seal_file(&alias, image(&[SAMPLE.t_ns]))
    });
    let next = store.0.join("g2.seg");
    engine.seal_file(&next, image(&[SAMPLE.t_ns])).unwrap();
}

#[test]
fn a_retired_name_in_another_case_is_refused() {
    let store = Store::new("retired-case");
    let engine = store.recover(&[]);
    append_and_seal(&engine, &store, "g1.seg").unwrap();
    let policy = RetentionPolicy {
        max_age_ns: None,
        max_bytes: Some(0),
    };
    assert_eq!(engine.expire(policy, SAMPLE.t_ns).unwrap(), 1);
    assert_refused(&engine, &store, |wal| seal(&engine, wal, &store, "G1.seg"));
}

#[test]
fn a_name_that_is_the_same_file_in_another_spelling_is_refused() {
    for (index, (first, second)) in SPELLINGS.into_iter().enumerate() {
        let store = Store::new(&format!("spelling-{index}"));
        let engine = store.recover(&[]);
        append_and_seal(&engine, &store, first).unwrap();
        // Whether the names are one file depends on the filesystem.
        if store.0.join(second).exists() {
            assert_refused(&engine, &store, |wal| seal(&engine, wal, &store, second));
        } else {
            append_and_seal(&engine, &store, second).unwrap();
        }
    }
}

#[test]
fn a_recovered_name_in_another_spelling_is_refused() {
    for (index, (first, second)) in SPELLINGS.into_iter().enumerate() {
        let store = Store::new(&format!("recovered-spelling-{index}"));
        append_and_seal(&store.recover(&[]), &store, first).unwrap();
        let engine = store.recover(&[first]);
        // Whether the names are one file depends on the filesystem.
        if store.0.join(second).exists() {
            assert_refused(&engine, &store, |wal| seal(&engine, wal, &store, second));
        } else {
            append_and_seal(&engine, &store, second).unwrap();
        }
    }
}

#[test]
fn a_retired_name_in_another_spelling_is_refused() {
    let policy = RetentionPolicy {
        max_age_ns: None,
        max_bytes: Some(0),
    };
    for (index, (first, second)) in SPELLINGS.into_iter().enumerate() {
        let store = Store::new(&format!("retired-spelling-{index}"));
        let engine = store.recover(&[]);
        append_and_seal(&engine, &store, first).unwrap();
        assert_eq!(engine.expire(policy, SAMPLE.t_ns).unwrap(), 1);
        // Whether the names are one file depends on the filesystem.
        if store.0.join(second).exists() {
            assert_refused(&engine, &store, |wal| seal(&engine, wal, &store, second));
        } else {
            append_and_seal(&engine, &store, second).unwrap();
        }
    }
}
