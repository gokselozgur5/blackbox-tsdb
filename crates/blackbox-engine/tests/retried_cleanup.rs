use blackbox_engine::{
    engine::{Engine, EngineError},
    head::Head,
    retention::RetentionPolicy,
    seal::SealError,
};
use blackbox_segment::footer::SegmentView;
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{fs, io, path::PathBuf};

mod common;

const ONE: SeriesId = SeriesId(1);
const SAMPLE: Sample = Sample {
    t_ns: 100,
    value: 1.0,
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
        let dir = format!("blackbox-retried-cleanup-{}-{name}", std::process::id());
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
}

/// A segment image holding one sample of series 1 at each time.
fn image(times: &[i64]) -> Vec<u8> {
    let samples: Vec<_> = times.iter().map(|&t_ns| (t_ns, 1.0)).collect();
    common::image(&[(ONE.0, &samples)])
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
fn a_retried_cleanup_keeps_a_segment_sealed_under_another_spelling() {
    let pairs = [
        ("\u{e9}.seg", "e\u{301}.seg"),
        ("a\u{3c3}.seg", "a\u{3c2}.seg"),
        ("\u{df}.seg", "ss.seg"),
    ];
    for (index, (first, second)) in pairs.into_iter().enumerate() {
        let store = Store::new(&format!("spelling-{index}"));
        let (head, mut file) = (Head::new(2, 8), store.wal());
        let engine = Engine::recover(head, Vec::new(), &mut file).unwrap();
        drop(file);
        append_and_seal(&engine, &store, first).unwrap();
        let policy = RetentionPolicy {
            max_age_ns: None,
            max_bytes: Some(0),
        };
        assert_eq!(engine.expire(policy, SAMPLE.t_ns).unwrap(), 1);
        let failed = engine.retry_retired_with(|path| {
            fs::remove_file(path)?;
            Err(io::Error::other("directory sync failed"))
        });
        assert!(failed.is_err(), "{failed:?}");

        let mut file = store.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        engine.append(&mut wal, ONE, SAMPLE).unwrap();
        // The entry is still pending, so its exact name stays refused.
        let refused = seal(&engine, &mut wal, &store, first);
        assert!(
            matches!(refused, Err(EngineError::Seal(SealError::Collision))),
            "{refused:?}"
        );
        seal(&engine, &mut wal, &store, second).unwrap();
        engine.retry_retired().unwrap();

        let kept = fs::read(store.0.join(second)).expect(second);
        assert_eq!(kept, image(&[SAMPLE.t_ns]));
        assert_eq!(count(&engine), 1);
    }
}

#[test]
fn a_retry_skips_the_operation_for_a_file_it_already_removed() {
    let store = Store::new("skipped");
    let (head, mut file) = (Head::new(2, 8), store.wal());
    let engine = Engine::recover(head, Vec::new(), &mut file).unwrap();
    drop(file);
    append_and_seal(&engine, &store, "g1.seg").unwrap();
    let policy = RetentionPolicy {
        max_age_ns: None,
        max_bytes: Some(0),
    };
    assert_eq!(engine.expire(policy, SAMPLE.t_ns).unwrap(), 1);
    let failed = engine.retry_retired_with(|path| {
        fs::remove_file(path)?;
        Err(io::Error::other("directory sync failed"))
    });
    assert!(failed.is_err(), "{failed:?}");
    let retried = engine.retry_retired_with(|_| panic!("called again"));
    assert!(retried.is_ok(), "{retried:?}");
}
