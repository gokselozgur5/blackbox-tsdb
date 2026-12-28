use blackbox_engine::{
    checkpoint::CheckpointError,
    engine::{Engine, EngineError},
    head::{Head, RestoreError},
    seal::SealError,
};
use blackbox_segment::footer::SegmentView;
use blackbox_wal::{
    crc32c, decode_record, plan_repair, AppendError, AppendIo, InjectedFault, LockedWal,
    RecordingIo, Sample, SealMark, SeriesId, WalAppender, WalHeader, WalRecord, WAL_HEADER_LEN,
};
use std::{fs, io, path::PathBuf};

mod common;

const ONE: SeriesId = SeriesId(1);

fn sample(t_ns: i64) -> Sample {
    Sample { t_ns, value: 1.0 }
}

/// A segment image holding one sample of series 1 at each time.
fn image(times: &[i64]) -> Vec<u8> {
    let pairs: Vec<_> = times.iter().map(|&t_ns| (t_ns, 1.0)).collect();
    common::image(&[(1, &pairs)])
}

#[test]
fn the_built_image_is_a_readable_segment() {
    let image = image(&[100, 101]);
    let segment = SegmentView::open(&image).unwrap();
    assert_eq!(segment.directory().entries()[0].sample_count, 2);
}

/// A disposable directory with an empty log.
struct Store(PathBuf);

impl Store {
    fn new(name: &str) -> Self {
        let dir = format!("blackbox-checkpoint-{}-{name}", std::process::id());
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

    /// Replaces the log by an empty one.
    fn rotate(&self, created_ns: i64) {
        let header = WalHeader {
            flags: 0,
            created_ns,
        };
        fs::write(self.file("log.wal"), header.encode()).unwrap();
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_checkpointed_seal_publishes_the_image_once() {
    let store = Store::new("publish");
    let engine = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(100)).unwrap();
    let path = store.file("g1.seg");
    engine
        .seal_file_checkpointed(&mut wal, &path, image(&[100]))
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), image(&[100]));
    let view = engine.snapshot().unwrap();
    assert_eq!(view.scan(ONE, 0, 200).unwrap(), [sample(100)]);
}

/// Appends one sample at each time, then seals them all into `g1.seg`.
fn seal_into(
    store: &Store,
    log: &mut impl AppendIo,
    times: &[i64],
) -> (Engine, Result<(), EngineError>) {
    let engine = Engine::new(Head::new(2, 8));
    let mut wal = WalAppender::open(log).unwrap();
    for &t_ns in times {
        engine.append(&mut wal, ONE, sample(t_ns)).unwrap();
    }
    let result = engine.seal_file_checkpointed(&mut wal, &store.file("g1.seg"), image(times));
    (engine, result)
}

fn scan(engine: &Engine) -> Vec<i64> {
    let view = engine.snapshot().unwrap();
    let samples = view.scan(ONE, i64::MIN, i64::MAX).unwrap();
    samples.iter().map(|sample| sample.t_ns).collect()
}

#[test]
fn reopen_reads_committed_records_from_the_segment_only() {
    for (name, times) in [("frontier", &[100][..]), ("older", &[100, 101])] {
        let store = Store::new(name);
        seal_into(&store, &mut store.wal(), times).1.unwrap();
        let log = fs::read(store.file("log.wal")).unwrap();
        let engine = Engine::reopen(Head::new(2, 8), vec![image(times)], &log).unwrap();
        assert_eq!(scan(&engine), times);
    }
}

/// Runs [seal_into] with one storage call of the log failing.
fn interrupted_seal(store: &Store, times: &[i64], failing_call: usize) {
    let mut log = RecordingIo::new(store.wal());
    let kind = io::ErrorKind::Other;
    log.inject(failing_call, InjectedFault::Fail { kind });
    let (_, result) = seal_into(store, &mut log, times);
    assert!(matches!(result, Err(EngineError::Checkpoint(_))));
}

/// Recovers with the images that the named files hold.
fn recover(store: &Store, names: &[&str]) -> Result<Engine, RestoreError> {
    let sealed = names.iter().map(|name| {
        let path = store.file(name);
        let image = fs::read(&path).unwrap();
        (path, image)
    });
    Engine::recover(Head::new(2, 8), sealed.collect(), &mut store.wal())
}

// Calls of the log: the opening read, a write and a sync for each sample, then
// the same for the begin mark and for the committed mark.
#[test]
fn a_sample_at_the_sealed_frontier_is_not_read_twice() {
    let store = Store::new("twice");
    interrupted_seal(&store, &[100], 5);
    let engine = recover(&store, &["g1.seg"]).unwrap();
    assert_eq!(scan(&engine), [100]);
}

#[test]
fn a_sample_below_the_sealed_frontier_does_not_stop_recovery() {
    let store = Store::new("below");
    interrupted_seal(&store, &[100, 101], 7);
    let engine = recover(&store, &["g1.seg"]).unwrap();
    assert_eq!(scan(&engine), [100, 101]);
}

/// The records of the log: the time of a sample or the kind of a mark.
fn records(store: &Store) -> Vec<String> {
    let log = fs::read(store.file("log.wal")).unwrap();
    let (mut offset, mut records) = (WAL_HEADER_LEN, Vec::new());
    while offset < log.len() {
        let (record, consumed) = decode_record(&log[offset..], offset as u64).unwrap();
        records.push(match record {
            WalRecord::Sample(_, sample) => sample.t_ns.to_string(),
            WalRecord::Mark(mark) => format!("{:?}", mark.kind()),
        });
        offset += consumed;
    }
    records
}

#[test]
fn a_recovered_commit_is_logged_and_outlives_its_file() {
    let store = Store::new("logged");
    interrupted_seal(&store, &[100], 5);
    let engine = recover(&store, &["g1.seg"]).unwrap();
    assert_eq!(records(&store), ["100", "Begin", "Committed"]);
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let early = engine.append(&mut wal, ONE, sample(99));
    assert!(format!("{early:?}").contains("prev_ns: 100"), "{early:?}");
    engine.append(&mut wal, ONE, sample(100)).unwrap();
    drop(file);
    // The segment has expired since: its records must not come back.
    assert_eq!(scan(&recover(&store, &[]).unwrap()), [100]);
}

#[test]
fn a_seal_without_its_file_is_aborted() {
    let store = Store::new("aborted");
    interrupted_seal(&store, &[100], 5);
    fs::remove_file(store.file("g1.seg")).unwrap();
    assert_eq!(scan(&recover(&store, &[]).unwrap()), [100]);
    assert_eq!(records(&store), ["100", "Begin", "Aborted"]);
    assert_eq!(scan(&recover(&store, &[]).unwrap()), [100]);
}

#[test]
fn an_equal_sample_logged_after_a_commit_is_kept() {
    let store = Store::new("equal");
    seal_into(&store, &mut store.wal(), &[100]).1.unwrap();
    let engine = recover(&store, &["g1.seg"]).unwrap();
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(100)).unwrap();
    drop(file);
    assert_eq!(records(&store), ["100", "Begin", "Committed", "100"]);
    assert_eq!(scan(&recover(&store, &["g1.seg"]).unwrap()), [100, 100]);
}

// The write and the sync of the begin mark, then of the committed mark.
#[test]
fn a_failed_mark_leaves_the_head_and_a_retry_succeeds() {
    for (call, published) in [(3, false), (4, false), (5, true), (6, true)] {
        let store = Store::new(&format!("mark-{call}"));
        let mut log = RecordingIo::new(store.wal());
        let kind = io::ErrorKind::Other;
        log.inject(call, InjectedFault::Fail { kind });
        let (engine, result) = seal_into(&store, &mut log, &[100]);
        assert!(matches!(result, Err(EngineError::Checkpoint(_))), "{call}");
        assert_eq!(store.file("g1.seg").exists(), published, "{call}");
        assert!(!store.file("g1.seg.tmp").exists(), "{call}");
        assert_eq!(scan(&engine), [100], "{call}");
        drop(log);
        let mut file = store.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        engine
            .seal_file_checkpointed(&mut wal, &store.file("g1.seg"), image(&[100]))
            .unwrap();
        assert_eq!(scan(&engine), [100], "{call}");
        drop(file);
        assert_eq!(scan(&recover(&store, &["g1.seg"]).unwrap()), [100]);
    }
}

#[test]
fn a_failed_publication_is_aborted_or_retried() {
    let store = Store::new("publication");
    // A directory in place of the staging file makes the publication fail.
    fs::create_dir(store.file("g1.seg.tmp")).unwrap();
    let (engine, result) = seal_into(&store, &mut store.wal(), &[100]);
    assert!(matches!(
        result,
        Err(EngineError::Seal(SealError::Write(_)))
    ));
    assert_eq!(scan(&engine), [100]);
    assert_eq!(records(&store), ["100", "Begin"]);
    fs::remove_dir(store.file("g1.seg.tmp")).unwrap();
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine
        .seal_file_checkpointed(&mut wal, &store.file("g1.seg"), image(&[100]))
        .unwrap();
    drop(file);
    assert_eq!(records(&store), ["100", "Begin", "Begin", "Committed"]);
    assert_eq!(scan(&recover(&store, &["g1.seg"]).unwrap()), [100]);
}

#[test]
fn a_refused_destination_writes_nothing() {
    let store = Store::new("refused");
    fs::write(store.file("g1.seg"), image(&[7])).unwrap();
    let (engine, result) = seal_into(&store, &mut store.wal(), &[100]);
    assert!(matches!(
        result,
        Err(EngineError::Seal(SealError::Collision))
    ));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let long = format!("{}.seg", "a".repeat(215));
    for name in [long.as_str(), "g1.other"] {
        let result = engine.seal_file_checkpointed(&mut wal, &store.file(name), image(&[100]));
        assert!(matches!(result, Err(EngineError::Seal(_))), "{result:?}");
        assert!(!store.file(name).exists());
    }
    drop(file);
    assert_eq!(records(&store), ["100"]);
}

#[test]
fn another_image_under_the_marked_name_is_refused() {
    let store = Store::new("mismatch");
    interrupted_seal(&store, &[100], 5);
    let path = store.file("g1.seg");
    let log = fs::read(store.file("log.wal")).unwrap();
    let refused = CheckpointError::ImageMismatch(path.clone());
    let refused = Some(RestoreError::Checkpoint(refused));
    fs::write(&path, image(&[101])).unwrap();
    assert_eq!(recover(&store, &["g1.seg"]).err(), refused);
    // The same refusal when only the file on disk differs from the mark.
    let sealed = vec![(path.clone(), image(&[100]))];
    let result = Engine::recover(Head::new(2, 8), sealed, &mut store.wal());
    assert_eq!(result.err(), refused);
    assert_eq!(fs::read(store.file("log.wal")).unwrap(), log);
}

#[test]
fn a_read_only_reopen_refuses_an_open_seal() {
    let store = Store::new("read-only");
    interrupted_seal(&store, &[100], 5);
    let log = fs::read(store.file("log.wal")).unwrap();
    let open = CheckpointError::OpenSeal { offset: 42 };
    let refused = Some(RestoreError::Checkpoint(open));
    let reopened = Engine::reopen(Head::new(2, 8), vec![image(&[100])], &log);
    assert_eq!(reopened.err(), refused);
    assert_eq!(Head::new(2, 8).replayed(&log).err(), refused);
}

#[test]
fn a_resolution_without_its_open_seal_is_refused() {
    let image = image(&[100]);
    let begin = SealMark::begin(image.len() as u64, crc32c(&image), b"g1.seg").unwrap();
    let other = SealMark::begin(1, 2, b"g1.seg").unwrap();
    for marks in [
        vec![begin.committed()],
        vec![begin.aborted()],
        vec![begin.clone(), other.committed()],
        vec![begin.clone(), begin.aborted(), begin.committed()],
        vec![begin.clone(), begin.committed(), other.aborted()],
        vec![
            begin.clone(),
            begin.committed(),
            begin.aborted(),
            begin.aborted(),
        ],
    ] {
        let store = Store::new("unmatched");
        let mut file = store.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        let mut offset = 0;
        for mark in &marks {
            offset = wal.written_end() as u64;
            wal.append_mark(mark).unwrap();
        }
        drop(file);
        let unmatched = CheckpointError::UnmatchedMark { offset };
        let refused = Some(RestoreError::Checkpoint(unmatched));
        assert_eq!(recover(&store, &[]).err(), refused, "{marks:?}");
    }
}

// Recovery reads the log twice, then writes and syncs one mark.
#[test]
fn recovery_repeats_after_failing_to_record_its_decision() {
    for (call, published) in [(2, true), (3, true), (2, false), (3, false)] {
        let store = Store::new(&format!("decide-{call}-{published}"));
        interrupted_seal(&store, &[100], 5);
        if !published {
            fs::remove_file(store.file("g1.seg")).unwrap();
        }
        let sealed = || match published {
            true => vec![(store.file("g1.seg"), image(&[100]))],
            false => Vec::new(),
        };
        let mut log = RecordingIo::new(store.wal());
        let kind = io::ErrorKind::Other;
        log.inject(call, InjectedFault::Fail { kind });
        let failed = Engine::recover(Head::new(2, 8), sealed(), &mut log).err();
        let mark = CheckpointError::Mark(AppendError::Io(kind));
        assert_eq!(failed, Some(RestoreError::Checkpoint(mark)));
        drop(log);
        let engine = Engine::recover(Head::new(2, 8), sealed(), &mut store.wal());
        assert_eq!(scan(&engine.unwrap()), [100], "{call} {published}");
        assert_eq!(records(&store).len(), 3, "{call} {published}");
    }
}

/// Leaves the directory as a crash would: `log` as the log, `staged` bytes of
/// the image in the staging file or the whole image under its final name.
fn crash_at(store: &Store, log: &[u8], staged: Option<usize>, renamed: bool) {
    fs::write(store.file("log.wal"), log).unwrap();
    let _ = fs::remove_file(store.file("g1.seg"));
    let _ = fs::remove_file(store.file("g1.seg.tmp"));
    if let Some(len) = staged {
        fs::write(store.file("g1.seg.tmp"), &image(&[100])[..len]).unwrap();
    }
    if renamed {
        fs::write(store.file("g1.seg"), image(&[100])).unwrap();
    }
}

fn recovered_after_repair(store: &Store) -> Vec<i64> {
    plan_repair(&mut store.wal()).unwrap().apply().unwrap();
    let published = store.file("g1.seg").exists();
    let names: &[&str] = if published { &["g1.seg"] } else { &[] };
    scan(&recover(store, names).unwrap())
}

#[test]
fn a_crash_between_any_two_steps_keeps_the_sample_once() {
    let store = Store::new("matrix");
    seal_into(&store, &mut store.wal(), &[100]).1.unwrap();
    let log = fs::read(store.file("log.wal")).unwrap();
    // Header and sample end at 42; the begin mark ends where its frame does.
    let begun = 42 + 18 + 20 + "g1.seg".len();
    let full = image(&[100]).len();
    // Before the begin mark is durable nothing else has started.
    for cut in 42..begun {
        crash_at(&store, &log[..cut], None, false);
        assert_eq!(recovered_after_repair(&store), [100], "cut {cut}");
    }
    // Staging, its file sync, the rename and the directory sync.
    let files = [None, Some(0), Some(full / 2), Some(full)].map(|staged| (staged, false));
    for (staged, renamed) in files.into_iter().chain([(None, true)]) {
        crash_at(&store, &log[..begun], staged, renamed);
        assert_eq!(
            recovered_after_repair(&store),
            [100],
            "{staged:?} {renamed}"
        );
    }
    // The committed mark is written only after the file is durable.
    for cut in begun + 1..=log.len() {
        crash_at(&store, &log[..cut], None, true);
        assert_eq!(recovered_after_repair(&store), [100], "cut {cut}");
        assert_eq!(records(&store), ["100", "Begin", "Committed"]);
    }
}

// A log as written by the build without seal marks: two samples of series 1.
const UNMARKED: &[u8] = b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0\
    \x58\x1d\xfe\x76\x08\0\x01\0\0\0\x64\0\0\0\0\0\0\0\0\0\0\0\0\0\xf0\x3f\
    \xa6\x10\xf2\x84\x08\0\x01\0\0\0\x65\0\0\0\0\0\0\0\0\0\0\0\0\0\xf0\x3f";

#[test]
fn a_directory_without_marks_opens_as_before() {
    let store = Store::new("unmarked");
    fs::write(store.file("log.wal"), UNMARKED).unwrap();
    fs::write(store.file("g0.seg"), image(&[50])).unwrap();
    let engine = recover(&store, &["g0.seg"]).unwrap();
    assert_eq!(scan(&engine), [50, 100, 101]);
    let sealed = vec![image(&[50])];
    let engine = Engine::reopen(Head::new(2, 8), sealed, UNMARKED).unwrap();
    assert_eq!(scan(&engine), [50, 100, 101]);
    assert_eq!(fs::read(store.file("log.wal")).unwrap(), UNMARKED);
}

// Without a mark nothing tells that the log was never rotated.
#[test]
fn an_unmarked_log_left_unrotated_behaves_as_before() {
    let sealed = vec![image(&[101])];
    let engine = Engine::reopen(Head::new(2, 8), sealed, &UNMARKED[..42]);
    assert!(engine.is_err());
    let sealed = vec![image(&[100])];
    let engine = Engine::reopen(Head::new(2, 8), sealed, &UNMARKED[..42]).unwrap();
    assert_eq!(scan(&engine), [100, 100]);
}

#[test]
fn a_failed_begin_mark_poisons_the_session() {
    let store = Store::new("poisoned");
    let mut log = RecordingIo::new(store.wal());
    let kind = io::ErrorKind::Other;
    log.inject(3, InjectedFault::Fail { kind });
    let engine = Engine::new(Head::new(2, 8));
    let mut wal = WalAppender::open(&mut log).unwrap();
    engine.append(&mut wal, ONE, sample(100)).unwrap();
    let path = store.file("g1.seg");
    for expected in [AppendError::Io(kind), AppendError::Poisoned] {
        let result = engine.seal_file_checkpointed(&mut wal, &path, image(&[100]));
        assert!(matches!(result, Err(EngineError::Checkpoint(e)) if e == expected));
        assert!(!path.exists());
    }
}

#[test]
fn a_seal_missing_a_record_of_another_engine_is_refused() {
    let store = Store::new("foreign");
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let first = Engine::new(Head::new(2, 8));
    first.append(&mut wal, ONE, sample(100)).unwrap();
    let second = Engine::new(Head::new(2, 8));
    second.append(&mut wal, ONE, sample(101)).unwrap();
    let log = fs::read(store.file("log.wal")).unwrap();
    let path = store.file("g1.seg");
    let result = second.seal_file_checkpointed(&mut wal, &path, image(&[101]));
    assert!(
        matches!(
            result,
            Err(EngineError::UnsealedRecords {
                logged: 2,
                sealed: 1
            })
        ),
        "{result:?}"
    );
    assert_eq!(fs::read(store.file("log.wal")).unwrap(), log);
    assert!(!path.exists());
}

#[test]
fn a_surviving_frame_of_a_failed_append_does_not_block_the_seal() {
    let store = Store::new("survivor");
    let mut log = RecordingIo::new(store.wal());
    let kind = io::ErrorKind::Other;
    log.inject(4, InjectedFault::Fail { kind });
    let engine = Engine::new(Head::new(2, 8));
    let mut wal = WalAppender::open(&mut log).unwrap();
    engine.append(&mut wal, ONE, sample(100)).unwrap();
    assert!(engine.append(&mut wal, ONE, sample(101)).is_err());
    drop(log);
    assert_eq!(records(&store), ["100", "101"]);
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let path = store.file("g1.seg");
    engine
        .seal_file_checkpointed(&mut wal, &path, image(&[100]))
        .unwrap();
    drop(file);
    let engine = recover(&store, &["g1.seg"]).unwrap();
    assert_eq!(scan(&engine), [100]);
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(102)).unwrap();
    let path = store.file("g2.seg");
    engine
        .seal_file_checkpointed(&mut wal, &path, image(&[102]))
        .unwrap();
    assert_eq!(scan(&engine), [100, 102]);
}

#[test]
fn a_repair_that_drops_a_failed_frame_does_not_block_the_seal() {
    for unmarked in [false, true] {
        let store = Store::new(&format!("repaired-{unmarked}"));
        let mut log = RecordingIo::new(store.wal());
        let kind = io::ErrorKind::Other;
        log.inject(4, InjectedFault::Fail { kind });
        let engine = Engine::new(Head::new(2, 8));
        let mut wal = WalAppender::open(&mut log).unwrap();
        engine.append(&mut wal, ONE, sample(100)).unwrap();
        assert!(engine.append(&mut wal, ONE, sample(101)).is_err());
        drop(log);
        let mut bytes = fs::read(store.file("log.wal")).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(store.file("log.wal"), bytes).unwrap();
        let mut file = store.wal();
        plan_repair(&mut file).unwrap().apply().unwrap();
        let mut wal = WalAppender::open(&mut file).unwrap();
        let mut last = 100;
        if unmarked {
            let path = store.file("a.seg");
            engine.seal_file(&path, image(&[100])).unwrap();
            engine.append(&mut wal, ONE, sample(102)).unwrap();
            last = 102;
        }
        let path = store.file("g1.seg");
        engine
            .seal_file_checkpointed(&mut wal, &path, image(&[last]))
            .unwrap();
        wal.append(ONE, sample(103)).unwrap();
        engine.append(&mut wal, ONE, sample(104)).unwrap();
        let path = store.file("g2.seg");
        let result = engine.seal_file_checkpointed(&mut wal, &path, image(&[104]));
        let refused = matches!(
            result,
            Err(EngineError::UnsealedRecords {
                logged: 2,
                sealed: 1
            })
        );
        assert!(refused, "{result:?}");
    }
}

#[test]
fn a_rotated_log_forgets_records_sealed_without_marks() {
    let store = Store::new("rotated");
    let first = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    first.append(&mut wal, ONE, sample(100)).unwrap();
    first
        .seal_file(&store.file("a.seg"), image(&[100]))
        .unwrap();
    drop(file);
    let (flags, created_ns) = (0, 7);
    let header = WalHeader { flags, created_ns };
    fs::write(store.file("log.wal"), header.encode()).unwrap();
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let second = Engine::new(Head::new(2, 8));
    second.append(&mut wal, ONE, sample(101)).unwrap();
    first.append(&mut wal, ONE, sample(102)).unwrap();
    let log = fs::read(store.file("log.wal")).unwrap();
    let path = store.file("b.seg");
    let result = first.seal_file_checkpointed(&mut wal, &path, image(&[102]));
    let refused = matches!(
        result,
        Err(EngineError::UnsealedRecords {
            logged: 2,
            sealed: 1
        })
    );
    assert!(refused, "{result:?}");
    assert_eq!(fs::read(store.file("log.wal")).unwrap(), log);
    assert!(!path.exists());
}

#[test]
fn a_record_sealed_without_marks_stays_counted_on_the_same_log() {
    let store = Store::new("same-log");
    let engine = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(100)).unwrap();
    engine
        .seal_file(&store.file("a.seg"), image(&[100]))
        .unwrap();
    engine.append(&mut wal, ONE, sample(101)).unwrap();
    engine
        .seal_file_checkpointed(&mut wal, &store.file("b.seg"), image(&[101]))
        .unwrap();
}

#[test]
fn a_retried_unmarked_seal_is_counted_once() {
    for direct in [false, true] {
        let store = Store::new(&format!("once-{direct}"));
        let engine = Engine::new(Head::new(2, 8));
        let mut file = store.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        engine.append(&mut wal, ONE, sample(100)).unwrap();
        let path = store.file("a.seg");
        fs::create_dir(store.file("a.seg.tmp")).unwrap();
        assert!(engine.seal_file(&path, image(&[100])).is_err());
        fs::remove_dir(store.file("a.seg.tmp")).unwrap();
        engine.seal_file(&path, image(&[100])).unwrap();
        engine.append(&mut wal, ONE, sample(101)).unwrap();
        if direct {
            wal.append(ONE, sample(102)).unwrap();
        }
        let path = store.file("b.seg");
        let result = engine.seal_file_checkpointed(&mut wal, &path, image(&[101]));
        let refused = matches!(
            result,
            Err(EngineError::UnsealedRecords {
                logged: 3,
                sealed: 1
            })
        );
        assert!(if direct { refused } else { result.is_ok() }, "{result:?}");
    }
}

/// Appends 100 through a new engine, rotates the log and appends 101.
fn spanning_two_logs(store: &Store) -> Engine {
    let engine = Engine::new(Head::new(2, 8));
    for (created_ns, t_ns) in [(0, 100), (7, 101)] {
        store.rotate(created_ns);
        let mut file = store.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        engine.append(&mut wal, ONE, sample(t_ns)).unwrap();
    }
    engine
}

/// Asserts that the seal is refused and leaves the log and the directory alone.
fn refused_seal(store: &Store, engine: &Engine, times: &[i64], logged_records: usize) {
    let log = fs::read(store.file("log.wal")).unwrap();
    let path = store.file("g2.seg");
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let result = engine.seal_file_checkpointed(&mut wal, &path, image(times));
    let refused = matches!(
        result,
        Err(EngineError::UnsealedRecords { logged, sealed })
            if logged == logged_records && sealed == times.len()
    );
    assert!(refused, "{result:?}");
    assert_eq!(fs::read(store.file("log.wal")).unwrap(), log);
    assert!(!path.exists());
}

#[test]
fn samples_of_a_rotated_log_do_not_hide_another_engine() {
    let store = Store::new("spanning-foreign");
    let engine = spanning_two_logs(&store);
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let other = Engine::new(Head::new(2, 8));
    other.append(&mut wal, ONE, sample(102)).unwrap();
    drop(file);
    refused_seal(&store, &engine, &[100, 101], 2);
}

#[test]
fn an_unmarked_seal_over_two_logs_does_not_hide_another_engine() {
    let store = Store::new("unmarked-foreign");
    let engine = spanning_two_logs(&store);
    engine
        .seal_file(&store.file("a.seg"), image(&[100, 101]))
        .unwrap();
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let other = Engine::new(Head::new(2, 8));
    other.append(&mut wal, ONE, sample(102)).unwrap();
    engine.append(&mut wal, ONE, sample(103)).unwrap();
    drop(file);
    refused_seal(&store, &engine, &[103], 3);
}

#[test]
fn a_head_that_spans_two_logs_is_sealed() {
    for unmarked in [false, true] {
        let store = Store::new(&format!("spanning-{unmarked}"));
        let engine = spanning_two_logs(&store);
        let mut file = store.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        let (mut times, path) = (vec![100, 101], store.file("g1.seg"));
        if unmarked {
            engine.seal_file(&path, image(&times)).unwrap();
            engine.append(&mut wal, ONE, sample(102)).unwrap();
            times = vec![102];
        }
        engine
            .seal_file_checkpointed(&mut wal, &store.file("g2.seg"), image(&times))
            .unwrap();
    }
}

#[test]
fn a_poisoned_retry_does_not_block_the_seal_after_a_repair() {
    for seal in [false, true] {
        let store = Store::new(&format!("retried-{seal}"));
        let mut log = RecordingIo::new(store.wal());
        let kind = io::ErrorKind::Other;
        log.inject(4, InjectedFault::Fail { kind });
        let engine = Engine::new(Head::new(2, 8));
        let mut wal = WalAppender::open(&mut log).unwrap();
        engine.append(&mut wal, ONE, sample(100)).unwrap();
        assert!(engine.append(&mut wal, ONE, sample(101)).is_err());
        let path = store.file("g1.seg");
        let retried = if seal {
            engine.seal_file_checkpointed(&mut wal, &path, image(&[100]))
        } else {
            engine.append(&mut wal, ONE, sample(101))
        };
        assert!(retried.is_err());
        drop(log);
        let mut bytes = fs::read(store.file("log.wal")).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(store.file("log.wal"), bytes).unwrap();
        let mut file = store.wal();
        plan_repair(&mut file).unwrap().apply().unwrap();
        let mut wal = WalAppender::open(&mut file).unwrap();
        engine
            .seal_file_checkpointed(&mut wal, &path, image(&[100]))
            .unwrap();
    }
}

#[test]
fn a_seal_refused_on_another_log_does_not_block_the_right_log() {
    let (store, other) = (Store::new("right-log"), Store::new("wrong-log"));
    other.rotate(7);
    let mut other_file = other.wal();
    let mut other_wal = WalAppender::open(&mut other_file).unwrap();
    for t_ns in [1, 2] {
        other_wal.append(ONE, sample(t_ns)).unwrap();
    }
    let engine = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(100)).unwrap();
    let path = store.file("g1.seg");
    let refused = engine.seal_file_checkpointed(&mut other_wal, &path, image(&[100]));
    assert!(
        matches!(refused, Err(EngineError::UnsealedRecords { .. })),
        "{refused:?}"
    );
    engine
        .seal_file_checkpointed(&mut wal, &path, image(&[100]))
        .unwrap();
}

/// Builds an engine from a log holding 100, then appends 101 through it,
/// after replacing the log when `rotated` is set.
fn restored(store: &Store, reopen: bool, rotated: bool) -> Engine {
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    wal.append(ONE, sample(100)).unwrap();
    drop(file);
    let log = fs::read(store.file("log.wal")).unwrap();
    let engine = match reopen {
        true => Engine::reopen(Head::new(2, 8), Vec::new(), &log),
        false => recover(store, &[]),
    };
    let engine = engine.unwrap();
    if rotated {
        store.rotate(7);
    }
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(101)).unwrap();
    engine
}

#[test]
fn a_restored_engine_sees_a_rotation_before_its_first_append() {
    for reopen in [false, true] {
        let store = Store::new(&format!("restored-{reopen}"));
        let engine = restored(&store, reopen, true);
        let mut file = store.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        let other = Engine::new(Head::new(2, 8));
        other.append(&mut wal, ONE, sample(102)).unwrap();
        drop(file);
        refused_seal(&store, &engine, &[100, 101], 2);
    }
}

#[test]
fn a_restored_engine_seals_its_own_samples() {
    for (reopen, rotated) in [(false, true), (true, true), (false, false), (true, false)] {
        let store = Store::new(&format!("own-{reopen}-{rotated}"));
        let engine = restored(&store, reopen, rotated);
        let mut file = store.wal();
        let mut wal = WalAppender::open(&mut file).unwrap();
        let path = store.file("g1.seg");
        engine
            .seal_file_checkpointed(&mut wal, &path, image(&[100, 101]))
            .unwrap();
    }
}

#[test]
fn a_repair_that_drops_an_acknowledged_frame_needs_a_rotation() {
    let store = Store::new("acknowledged");
    let engine = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(100)).unwrap();
    engine.append(&mut wal, ONE, sample(101)).unwrap();
    drop(file);
    let mut bytes = fs::read(store.file("log.wal")).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(store.file("log.wal"), bytes).unwrap();
    plan_repair(&mut store.wal()).unwrap().apply().unwrap();
    for _ in 0..2 {
        refused_seal(&store, &engine, &[100, 101], 1);
    }
    let path = store.file("a.seg");
    engine.seal_file(&path, image(&[100, 101])).unwrap();
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(102)).unwrap();
    drop(file);
    refused_seal(&store, &engine, &[102], 2);
    store.rotate(7);
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let path = store.file("g1.seg");
    engine
        .seal_file_checkpointed(&mut wal, &path, image(&[102]))
        .unwrap();
}

#[test]
fn a_seal_after_a_repair_dropped_the_only_unsealed_frame_is_refused() {
    let store = Store::new("only-unsealed");
    let engine = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(100)).unwrap();
    let path = store.file("g1.seg");
    engine
        .seal_file_checkpointed(&mut wal, &path, image(&[100]))
        .unwrap();
    engine.append(&mut wal, ONE, sample(101)).unwrap();
    drop(file);
    let mut bytes = fs::read(store.file("log.wal")).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(store.file("log.wal"), bytes).unwrap();
    plan_repair(&mut store.wal()).unwrap().apply().unwrap();
    for _ in 0..2 {
        refused_seal(&store, &engine, &[101], 0);
    }
    engine
        .seal_file(&store.file("a.seg"), image(&[101]))
        .unwrap();
    let recovered = recover(&store, &["g1.seg", "a.seg"]).unwrap();
    assert_eq!(scan(&recovered), [100, 101]);
}

#[test]
fn an_unmarked_seal_of_the_lost_samples_allows_checkpointed_seals_again() {
    let store = Store::new("lost-then-unmarked");
    let engine = Engine::new(Head::new(2, 8));
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(100)).unwrap();
    let path = store.file("g1.seg");
    engine
        .seal_file_checkpointed(&mut wal, &path, image(&[100]))
        .unwrap();
    engine.append(&mut wal, ONE, sample(101)).unwrap();
    drop(file);
    let mut bytes = fs::read(store.file("log.wal")).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(store.file("log.wal"), bytes).unwrap();
    plan_repair(&mut store.wal()).unwrap().apply().unwrap();
    let mut file = store.wal();
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine.append(&mut wal, ONE, sample(102)).unwrap();
    let path = store.file("a.seg");
    engine.seal_file(&path, image(&[101, 102])).unwrap();
    engine.append(&mut wal, ONE, sample(103)).unwrap();
    let path = store.file("g2.seg");
    engine
        .seal_file_checkpointed(&mut wal, &path, image(&[103]))
        .unwrap();
    drop(file);
    let recovered = recover(&store, &["g1.seg", "a.seg", "g2.seg"]).unwrap();
    assert_eq!(scan(&recovered), [100, 101, 102, 103]);
}
