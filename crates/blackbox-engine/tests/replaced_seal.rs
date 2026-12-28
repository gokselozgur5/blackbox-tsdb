//! A segment whose seal was retried under another name.

mod common;

use blackbox_engine::{
    checkpoint::CheckpointError,
    engine::{Engine, EngineError},
    head::{Head, RestoreError},
};
use blackbox_segment::footer::SegmentView;
use blackbox_wal::{
    InjectedFault, LockedWal, RecordingIo, Sample, SeriesId, WalAppender, WalHeader,
};
use std::{fs, io, path::PathBuf};

/// A segment image holding one sample of series 1 at time 100.
fn image() -> Vec<u8> {
    image_of(&[100])
}

/// A segment image holding samples of series 1 at the given times.
fn image_of(times: &[i64]) -> Vec<u8> {
    let samples: Vec<_> = times.iter().map(|&t_ns| (t_ns, 1.0)).collect();
    common::image(&[(1, &samples)])
}

/// A disposable directory with an empty log.
struct Store(PathBuf);

impl Store {
    fn new(name: &str) -> Self {
        let dir = format!("blackbox-replaced-{}-{name}", std::process::id());
        let store = Self(std::env::temp_dir().join(dir));
        fs::create_dir(&store.0).unwrap();
        let (flags, created_ns) = (0, 0);
        let header = WalHeader { flags, created_ns };
        fs::write(store.file("log.wal"), header.encode()).unwrap();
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
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_built_image_is_a_readable_segment() {
    assert!(SegmentView::open(&image()).is_ok());
}

const ONE: SeriesId = SeriesId(1);

/// Appends a sample and seals it into `g1.seg`, failing the committed mark.
fn interrupted(store: &Store) -> Engine {
    interrupted_at(store, 5)
}

/// [interrupted] failing at `call`: 5 writes the committed mark and 6 syncs it,
/// which leaves the whole mark in the log.
fn interrupted_at(store: &Store, call: usize) -> Engine {
    let engine = Engine::new(Head::new(2, 8));
    let mut log = RecordingIo::new(store.wal());
    // The opening read, the sample and the begin mark come first.
    let kind = io::ErrorKind::Other;
    log.inject(call, InjectedFault::Fail { kind });
    let mut wal = WalAppender::open(&mut log).unwrap();
    let sample = Sample {
        t_ns: 100,
        value: 1.0,
    };
    engine.append(&mut wal, ONE, sample).unwrap();
    let result = engine.seal_file_checkpointed(&mut wal, &store.file("g1.seg"), image());
    assert!(matches!(result, Err(EngineError::Checkpoint(_))));
    engine
}

fn retry(store: &Store, engine: &Engine, name: &str) {
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine
        .seal_file_checkpointed(&mut wal, &store.file(name), image())
        .unwrap();
}

/// Recovers with the named files and returns the times that are read.
fn recover(store: &Store, names: &[&str]) -> Result<Vec<i64>, RestoreError> {
    let sealed = names
        .iter()
        .map(|name| (store.file(name), fs::read(store.file(name)).unwrap()));
    let engine = Engine::recover(Head::new(2, 8), sealed.collect(), &mut store.wal())?;
    Ok(times(&engine))
}

fn times(engine: &Engine) -> Vec<i64> {
    let view = engine.snapshot().unwrap();
    let samples = view.scan(ONE, i64::MIN, i64::MAX).unwrap();
    samples.iter().map(|sample| sample.t_ns).collect()
}

/// Reopens from the log with that many copies of [image] and reads the times.
fn reopen(store: &Store, copies: usize) -> Result<Vec<i64>, RestoreError> {
    let bytes = fs::read(store.file("log.wal")).unwrap();
    let engine = Engine::reopen(Head::new(2, 8), vec![image(); copies], &bytes)?;
    Ok(times(&engine))
}

#[test]
fn a_retry_under_the_same_name_reads_the_sample_once() {
    let store = Store::new("same-name");
    let engine = interrupted(&store);
    retry(&store, &engine, "g1.seg");
    assert_eq!(recover(&store, &["g1.seg"]), Ok(vec![100]));
}

#[test]
fn a_segment_published_under_two_names_is_not_read_twice() {
    let store = Store::new("two-names");
    let engine = interrupted(&store);
    retry(&store, &engine, "g2.seg");
    let refused = CheckpointError::ReplacedSeal(store.file("g1.seg"));
    let refused = Err(RestoreError::Checkpoint(refused));
    assert_eq!(recover(&store, &["g1.seg", "g2.seg"]), refused);
    // The refusal writes nothing, so it repeats until the extra file is gone.
    assert_eq!(recover(&store, &["g1.seg", "g2.seg"]), refused);
    assert_eq!(recover(&store, &["g2.seg"]), Ok(vec![100]));
}

#[test]
fn reopen_does_not_read_a_segment_published_under_two_names_twice() {
    let store = Store::new("reopened-two-names");
    let engine = interrupted(&store);
    retry(&store, &engine, "g2.seg");
    let read = reopen(&store, 2);
    let refused = CheckpointError::ReplacedImage { index: 1 };
    assert_eq!(read, Err(RestoreError::Checkpoint(refused)));
    assert_eq!(reopen(&store, 1), Ok(vec![100]));
}

#[test]
fn a_return_to_the_first_name_reads_the_sample_once() {
    let store = Store::new("returned");
    let engine = interrupted(&store);
    // A directory in place of the staging file makes this publication fail.
    fs::create_dir(store.file("g2.seg.tmp")).unwrap();
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let failed = engine.seal_file_checkpointed(&mut wal, &store.file("g2.seg"), image());
    assert!(matches!(failed, Err(EngineError::Seal(_))), "{failed:?}");
    drop(file);
    retry(&store, &engine, "g1.seg");
    assert_eq!(recover(&store, &["g1.seg"]), Ok(vec![100]));
}

/// The first commit of a file is still read after a later seal reuses its name.
/// Only an engine that does not know the name, such as a reopened one, accepts it again.
#[test]
fn a_file_of_an_earlier_commit_is_not_refused() {
    let store = Store::new("earlier");
    let sample = Sample {
        t_ns: 100,
        value: 1.0,
    };
    let path = store.file("g1.seg");
    let engine = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample).unwrap();
    engine
        .seal_file_checkpointed(&mut wal, &path, image())
        .unwrap();
    drop(file);
    let bytes = fs::read(store.file("log.wal")).unwrap();
    let engine = Engine::reopen(Head::new(2, 8), vec![image()], &bytes).unwrap();
    let mut log = RecordingIo::new(store.wal());
    // Calls count from the opening read at 0; 5 writes the committed mark.
    let kind = io::ErrorKind::Other;
    log.inject(5, InjectedFault::Fail { kind });
    let mut wal = WalAppender::open(&mut log).unwrap();
    engine.append(&mut wal, ONE, sample).unwrap();
    let failed = engine.seal_file_checkpointed(&mut wal, &path, image());
    assert!(
        matches!(failed, Err(EngineError::Checkpoint(_))),
        "{failed:?}"
    );
    drop(log);
    retry(&store, &engine, "g2.seg");
    assert_eq!(recover(&store, &["g1.seg", "g2.seg"]), Ok(vec![100, 100]));
}

/// Retries the seal into `b/g1.seg`, a second directory with the same file name.
/// Each extra time is appended first and is part of the retried image.
fn retry_elsewhere(store: &Store, engine: &Engine, extra: &[i64]) {
    fs::create_dir(store.file("b")).unwrap();
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    for &t_ns in extra {
        let sample = Sample { t_ns, value: 1.0 };
        engine.append(&mut wal, ONE, sample).unwrap();
    }
    let image = image_of(&[&[100], extra].concat());
    engine
        .seal_file_checkpointed(&mut wal, &store.file("b/g1.seg"), image)
        .unwrap();
}

fn replaced(store: &Store, name: &str) -> Result<Vec<i64>, RestoreError> {
    let refused = CheckpointError::ReplacedSeal(store.file(name));
    Err(RestoreError::Checkpoint(refused))
}

#[test]
fn the_same_image_in_another_directory_is_not_read_twice() {
    let store = Store::new("other-directory");
    let engine = interrupted(&store);
    retry_elsewhere(&store, &engine, &[]);
    let read = recover(&store, &["g1.seg", "b/g1.seg"]);
    assert_eq!(read, replaced(&store, "b/g1.seg"));
    assert_eq!(recover(&store, &["b/g1.seg"]), Ok(vec![100]));
}

#[test]
fn a_larger_image_in_another_directory_is_not_read_twice() {
    let store = Store::new("larger-image");
    let engine = interrupted(&store);
    retry_elsewhere(&store, &engine, &[101]);
    let read = recover(&store, &["g1.seg", "b/g1.seg"]);
    assert_eq!(read, replaced(&store, "g1.seg"));
    assert_eq!(recover(&store, &["b/g1.seg"]), Ok(vec![100, 101]));
}

#[test]
fn a_retry_after_an_unsynced_commit_is_not_read_twice() {
    let store = Store::new("unsynced-commit");
    let engine = interrupted_at(&store, 6);
    retry_elsewhere(&store, &engine, &[]);
    let read = recover(&store, &["g1.seg", "b/g1.seg"]);
    assert_eq!(read, replaced(&store, "b/g1.seg"));
    assert_eq!(recover(&store, &["b/g1.seg"]), Ok(vec![100]));
}

#[test]
fn a_larger_retry_after_an_unsynced_commit_is_not_read_twice() {
    let store = Store::new("unsynced-commit-larger");
    let engine = interrupted_at(&store, 6);
    retry_elsewhere(&store, &engine, &[101]);
    let read = recover(&store, &["g1.seg", "b/g1.seg"]);
    assert_eq!(read, replaced(&store, "g1.seg"));
    assert_eq!(recover(&store, &["b/g1.seg"]), Ok(vec![100, 101]));
}

#[test]
fn a_retry_under_the_same_name_after_an_unsynced_commit_reads_once() {
    let store = Store::new("unsynced-commit-same-name");
    let engine = interrupted_at(&store, 6);
    retry(&store, &engine, "g1.seg");
    assert_eq!(recover(&store, &["g1.seg"]), Ok(vec![100]));
}

#[test]
fn reopen_does_not_read_a_retry_after_an_unsynced_commit_twice() {
    let store = Store::new("unsynced-commit-reopened");
    let engine = interrupted_at(&store, 6);
    retry(&store, &engine, "g2.seg");
    let refused = CheckpointError::ReplacedImage { index: 1 };
    assert_eq!(reopen(&store, 2), Err(RestoreError::Checkpoint(refused)));
    assert_eq!(reopen(&store, 1), Ok(vec![100]));
}

#[test]
fn an_open_retry_after_an_unsynced_commit_is_not_read_twice() {
    let store = Store::new("unsynced-commit-open");
    let engine = interrupted_at(&store, 6);
    // The aborted mark of the first commit moves the committed mark to call 5.
    seal_failing_at(&store, &engine, "g2.seg", None, &[100], Some(5));
    let read = recover(&store, &["g1.seg", "g2.seg"]);
    assert_eq!(read, replaced(&store, "g1.seg"));
    assert_eq!(recover(&store, &["g2.seg"]), Ok(vec![100]));
}

#[test]
fn two_committed_seals_of_one_image_are_both_read() {
    let store = Store::new("both-committed");
    let sample = Sample {
        t_ns: 100,
        value: 1.0,
    };
    fs::create_dir(store.file("b")).unwrap();
    let mut engine = Engine::new(Head::new(2, 8));
    for name in ["g1.seg", "b/g1.seg"] {
        let mut file = store.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        engine.append(&mut wal, ONE, sample).unwrap();
        engine
            .seal_file_checkpointed(&mut wal, &store.file(name), image())
            .unwrap();
        drop(file);
        // A reopened engine does not know the name, so it accepts it again.
        let bytes = fs::read(store.file("log.wal")).unwrap();
        engine = Engine::reopen(Head::new(2, 8), vec![image()], &bytes).unwrap();
    }
    let read = recover(&store, &["g1.seg", "b/g1.seg"]);
    assert_eq!(read, Ok(vec![100, 100]));
    assert_eq!(reopen(&store, 2), Ok(vec![100, 100]));
}

/// Appends `sample`, if any, and seals the image of `times` into `name`.
/// The write of the committed mark fails when `fails` is set.
fn seal_into(
    store: &Store,
    engine: &Engine,
    name: &str,
    sample: Option<i64>,
    times: &[i64],
    fails: bool,
) {
    // The committed mark is call 5 after a new sample and call 3 without one.
    let call = if sample.is_some() { 5 } else { 3 };
    seal_failing_at(store, engine, name, sample, times, fails.then_some(call));
}

/// [seal_into] failing at the given call of the log, if any.
fn seal_failing_at(
    store: &Store,
    engine: &Engine,
    name: &str,
    sample: Option<i64>,
    times: &[i64],
    call: Option<usize>,
) {
    let mut log = RecordingIo::new(store.wal());
    if let Some(call) = call {
        let kind = io::ErrorKind::Other;
        log.inject(call, InjectedFault::Fail { kind });
    }
    let mut wal = WalAppender::open(&mut log).unwrap();
    if let Some(t_ns) = sample {
        let sample = Sample { t_ns, value: 1.0 };
        engine.append(&mut wal, ONE, sample).unwrap();
    }
    let result = engine.seal_file_checkpointed(&mut wal, &store.file(name), image_of(times));
    let unresolved = matches!(result, Err(EngineError::Checkpoint(_)));
    assert!(
        if call.is_some() {
            unresolved
        } else {
            result.is_ok()
        },
        "{result:?}"
    );
}

/// Commits one sample at 100 as `a/g1.seg`, then reopens the engine.
fn reopened_after_commit(name: &str) -> (Store, Engine) {
    let store = Store::new(name);
    for dir in ["a", "b", "c"] {
        fs::create_dir(store.file(dir)).unwrap();
    }
    let engine = Engine::new(Head::new(2, 8));
    seal_into(&store, &engine, "a/g1.seg", Some(100), &[100], false);
    let bytes = fs::read(store.file("log.wal")).unwrap();
    let engine = Engine::reopen(Head::new(2, 8), vec![image()], &bytes).unwrap();
    (store, engine)
}

#[test]
fn a_committed_seal_under_another_name_does_not_cover_an_unresolved_file() {
    let (store, engine) = reopened_after_commit("another-name");
    seal_into(&store, &engine, "g2.seg", Some(100), &[100], true);
    seal_into(&store, &engine, "g3.seg", None, &[100], false);
    let read = recover(&store, &["a/g1.seg", "g2.seg", "g3.seg"]);
    assert_eq!(read, replaced(&store, "g2.seg"));
}

#[test]
fn an_open_seal_counts_beside_a_committed_seal_of_the_same_name() {
    let (store, engine) = reopened_after_commit("committed-and-open");
    seal_into(&store, &engine, "b/g1.seg", Some(100), &[100], true);
    seal_into(&store, &engine, "b/g1.seg", None, &[100], true);
    let read = recover(&store, &["a/g1.seg", "b/g1.seg"]);
    assert_eq!(read, Ok(vec![100, 100]));
}

/// Leaves `b/g1.seg` unresolved, commits a larger image as `last` and recovers.
fn recover_after_larger_commit(test: &str, last: &str) {
    let (store, engine) = reopened_after_commit(test);
    seal_into(&store, &engine, "b/g1.seg", Some(100), &[100], true);
    seal_into(&store, &engine, last, Some(101), &[100, 101], false);
    let read = recover(&store, &["a/g1.seg", "b/g1.seg", last]);
    assert_eq!(read, replaced(&store, "b/g1.seg"));
}

#[test]
fn a_larger_commit_under_the_same_name_does_not_cover_an_unresolved_file() {
    recover_after_larger_commit("larger-same-name", "c/g1.seg");
}

#[test]
fn a_larger_commit_under_another_name_does_not_cover_an_unresolved_file() {
    recover_after_larger_commit("larger-other-name", "c/g3.seg");
}

/// Commits `a/g1.seg`, starts a new log, then leaves the same image unresolved
/// in `name` and retries it there.
fn resealed_under_a_new_log(test: &str, name: &str) -> Store {
    let (store, _) = reopened_after_commit(test);
    let (flags, created_ns) = (0, 0);
    let header = WalHeader { flags, created_ns };
    fs::write(store.file("log.wal"), header.encode()).unwrap();
    let bytes = fs::read(store.file("log.wal")).unwrap();
    let engine = Engine::reopen(Head::new(2, 8), vec![image()], &bytes).unwrap();
    seal_into(&store, &engine, name, Some(100), &[100], true);
    seal_into(&store, &engine, name, None, &[100], false);
    store
}

#[test]
fn reopen_does_not_count_an_image_committed_by_an_earlier_log() {
    let store = resealed_under_a_new_log("earlier-log", "g2.seg");
    let refused = CheckpointError::ReplacedImage { index: 1 };
    assert_eq!(reopen(&store, 2), Err(RestoreError::Checkpoint(refused)));
    let read = recover(&store, &["a/g1.seg", "g2.seg"]);
    assert_eq!(read, Ok(vec![100, 100]));
}

#[test]
fn recover_refuses_generations_of_two_logs_with_the_same_file_name() {
    let store = resealed_under_a_new_log("earlier-log-same-name", "b/g1.seg");
    let refused = CheckpointError::ReplacedImage { index: 1 };
    assert_eq!(reopen(&store, 2), Err(RestoreError::Checkpoint(refused)));
    let read = recover(&store, &["a/g1.seg", "b/g1.seg"]);
    assert_eq!(read, replaced(&store, "b/g1.seg"));
    // Leaving out the file of the earlier log loses its sample.
    assert_eq!(recover(&store, &["b/g1.seg"]), Ok(vec![100]));
    fs::rename(store.file("a/g1.seg"), store.file("a/old.seg")).unwrap();
    let read = recover(&store, &["a/old.seg", "b/g1.seg"]);
    assert_eq!(read, Ok(vec![100, 100]));
}

#[test]
fn a_file_of_an_earlier_log_must_not_take_the_name_of_an_open_seal() {
    let store = resealed_under_a_new_log("earlier-log-open-name", "b/g1.seg");
    let sealed = vec![(store.file("b/g1.seg"), image())];
    let engine = Engine::recover(Head::new(2, 8), sealed, &mut store.wal()).unwrap();
    // A directory in place of the staging file makes this publication fail.
    fs::create_dir(store.file("b/g2.seg.tmp")).unwrap();
    {
        let mut file = store.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        let (t_ns, value) = (100, 1.0);
        engine
            .append(&mut wal, ONE, Sample { t_ns, value })
            .unwrap();
        let path = store.file("b/g2.seg");
        let failed = engine.seal_file_checkpointed(&mut wal, &path, image());
        assert!(matches!(failed, Err(EngineError::Seal(_))), "{failed:?}");
    }
    let log = fs::read(store.file("log.wal")).unwrap();
    // The file is taken for the open seal, so the sample in the log is lost.
    fs::rename(store.file("a/g1.seg"), store.file("a/g2.seg")).unwrap();
    let read = recover(&store, &["a/g2.seg", "b/g1.seg"]);
    assert_eq!(read, Ok(vec![100, 100]));
    // A name that no seal in the log uses keeps all three samples.
    fs::write(store.file("log.wal"), log).unwrap();
    fs::rename(store.file("a/g2.seg"), store.file("a/old.seg")).unwrap();
    let read = recover(&store, &["a/old.seg", "b/g1.seg"]);
    assert_eq!(read, Ok(vec![100, 100, 100]));
}

#[test]
fn recover_refuses_an_earlier_log_file_named_like_a_retried_seal() {
    let (store, _) = reopened_after_commit("earlier-log-retried-name");
    let (flags, created_ns) = (0, 0);
    let header = WalHeader { flags, created_ns };
    fs::write(store.file("log.wal"), header.encode()).unwrap();
    let bytes = fs::read(store.file("log.wal")).unwrap();
    let engine = Engine::reopen(Head::new(2, 8), vec![image()], &bytes).unwrap();
    seal_into(&store, &engine, "b/g1.seg", Some(100), &[100], true);
    seal_into(&store, &engine, "g2.seg", None, &[100], false);
    assert_eq!(times(&engine), [100, 100]);
    let read = recover(&store, &["a/g1.seg", "g2.seg"]);
    assert_eq!(read, replaced(&store, "a/g1.seg"));
    // Leaving out the named file loses its sample.
    assert_eq!(recover(&store, &["g2.seg"]), Ok(vec![100]));
    fs::rename(store.file("a/g1.seg"), store.file("a/old.seg")).unwrap();
    let read = recover(&store, &["a/old.seg", "g2.seg"]);
    assert_eq!(read, Ok(vec![100, 100]));
}

/// Appends `samples`, then fails to publish the image of `times` as `b/g1.seg`
/// after its begin mark is written.
fn fail_to_publish(store: &Store, engine: &Engine, samples: &[i64], times: &[i64]) {
    // A directory in place of the staging file makes this publication fail.
    fs::create_dir(store.file("b/g1.seg.tmp")).unwrap();
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    for &t_ns in samples {
        let sample = Sample { t_ns, value: 1.0 };
        engine.append(&mut wal, ONE, sample).unwrap();
    }
    let path = store.file("b/g1.seg");
    let failed = engine.seal_file_checkpointed(&mut wal, &path, image_of(times));
    assert!(matches!(failed, Err(EngineError::Seal(_))), "{failed:?}");
}

#[test]
fn a_committed_file_is_not_taken_for_an_open_seal_of_the_same_image() {
    let (store, engine) = reopened_after_commit("unpublished-same-image");
    fail_to_publish(&store, &engine, &[100], &[100]);
    assert_eq!(recover(&store, &["a/g1.seg"]), Ok(vec![100, 100]));
}

#[test]
fn a_committed_file_does_not_refuse_an_open_seal_of_another_image() {
    let (store, engine) = reopened_after_commit("unpublished-other-image");
    fail_to_publish(&store, &engine, &[101, 102], &[101, 102]);
    assert_eq!(recover(&store, &["a/g1.seg"]), Ok(vec![100, 101, 102]));
}

#[cfg(unix)]
#[test]
fn every_file_of_an_open_seal_is_synced_before_it_is_committed() {
    use std::os::unix::fs::PermissionsExt;

    let (store, engine) = reopened_after_commit("unsynced-directory");
    seal_into(&store, &engine, "b/g1.seg", Some(100), &[100], true);
    let file = |name| (store.file(name), fs::read(store.file(name)).unwrap());
    let (a, b) = (file("a/g1.seg"), file("b/g1.seg"));
    let mode = |bits| {
        let permissions = fs::Permissions::from_mode(bits);
        fs::set_permissions(store.file("b"), permissions).unwrap();
    };
    // The directory stays searchable but cannot be opened to be synced.
    mode(0o300);
    let results = [vec![a.clone(), b.clone()], vec![b, a]]
        .map(|sealed| Engine::recover(Head::new(2, 8), sealed, &mut store.wal()).map(|_| ()));
    mode(0o700);
    let kind = io::ErrorKind::PermissionDenied;
    let denied = || Err(RestoreError::Checkpoint(CheckpointError::Publish(kind)));
    assert_eq!(results, [denied(), denied()]);
}

/// The frame of a failed append stays in the log and the append is repeated, so
/// the retried seal covers as many records as its image holds samples.
#[test]
fn a_failed_append_frame_does_not_hide_a_retried_seal() {
    let store = Store::new("failed-append-frame");
    let engine = interrupted_at(&store, 6);
    let mut log = RecordingIo::new(store.wal());
    // Call 2 syncs the sample, after its frame is written.
    let kind = io::ErrorKind::Other;
    log.inject(2, InjectedFault::Fail { kind });
    let mut wal = WalAppender::open(&mut log).unwrap();
    let sample = Sample {
        t_ns: 101,
        value: 1.0,
    };
    assert!(engine.append(&mut wal, ONE, sample).is_err());
    drop(log);
    seal_into(&store, &engine, "g2.seg", Some(101), &[100, 101], false);
    let read = recover(&store, &["g1.seg", "g2.seg"]);
    assert_eq!(read, replaced(&store, "g1.seg"));
    assert_eq!(recover(&store, &["g2.seg"]), Ok(vec![100, 101]));
}

/// The log of a failed append that repeats a sample of an unsynced commit has
/// the records that a committed seal of both samples would leave.
#[test]
fn a_failed_append_of_an_equal_sample_does_not_hide_a_retried_seal() {
    let store = Store::new("failed-append-equal");
    let engine = interrupted_at(&store, 6);
    let mut log = RecordingIo::new(store.wal());
    // Call 2 syncs the sample, after its frame is written.
    let kind = io::ErrorKind::Other;
    log.inject(2, InjectedFault::Fail { kind });
    let mut wal = WalAppender::open(&mut log).unwrap();
    let sample = Sample {
        t_ns: 100,
        value: 1.0,
    };
    assert!(engine.append(&mut wal, ONE, sample).is_err());
    drop(log);
    seal_into(&store, &engine, "g2.seg", Some(100), &[100, 100], false);
    assert_eq!(times(&engine), [100, 100]);
    let read = recover(&store, &["g1.seg", "g2.seg"]);
    assert_eq!(read, replaced(&store, "g1.seg"));
    assert_eq!(recover(&store, &["g2.seg"]), Ok(vec![100, 100]));
}

#[test]
fn an_unmarked_retry_keeps_the_first_file_of_an_unsynced_commit() {
    let store = Store::new("unsynced-commit-unmarked");
    let engine = interrupted_at(&store, 6);
    engine.seal_file(&store.file("g1.seg"), image()).unwrap();
    seal_into(&store, &engine, "g2.seg", Some(101), &[101], false);
    let read = recover(&store, &["g1.seg", "g2.seg"]);
    assert_eq!(read, Ok(vec![100, 101]));
}

#[test]
fn the_first_file_of_an_unsynced_commit_is_refused_until_the_retry_covers_it() {
    for (name, call, refused) in [
        ("g1.seg", 2, true),
        ("g1.seg", 3, true),
        ("g1.seg", 4, false),
        ("g2.seg", 4, true),
    ] {
        let store = Store::new(&format!("unsynced-commit-{call}-{name}"));
        let engine = interrupted_at(&store, 6);
        seal_failing_at(&store, &engine, name, None, &[100], Some(call));
        let read = recover(&store, &["g1.seg"]);
        let expected = if refused {
            replaced(&store, "g1.seg")
        } else {
            Ok(vec![100])
        };
        assert_eq!(read, expected, "retry into {name} failing at {call}");
    }
}
