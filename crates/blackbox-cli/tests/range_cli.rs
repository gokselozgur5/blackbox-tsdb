use blackbox_engine::{engine::Engine, head::Head};
use blackbox_query::merge::merge;
use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
    views::IndexedSegmentView,
};
use blackbox_wal::{
    crc32c, decode_sample, encode_sample, InjectedFault, LockedWal, RecordingIo, Sample, SealMark,
    SeriesId, WalAppender, WalHeader, WAL_HEADER_LEN,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
        mpsc, Arc,
    },
    time::Duration,
};

struct Fixture(PathBuf);

impl Fixture {
    fn create() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "blackbox-range-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_wal(path: &Path, samples: &[(SeriesId, Sample)]) {
    let mut bytes = WalHeader {
        flags: 0,
        created_ns: 0,
    }
    .encode()
    .to_vec();
    for &(series, sample) in samples {
        bytes.extend(encode_sample(series, sample, bytes.len() as u64).unwrap());
    }
    fs::write(path, bytes).unwrap();
}

fn write_segment(path: &Path, input: &[(SeriesId, Sample)]) {
    fs::write(path, segment_image(input)).unwrap();
}

fn segment_image(input: &[(SeriesId, Sample)]) -> Vec<u8> {
    let mut series = std::collections::BTreeMap::<_, Vec<_>>::new();
    for &(id, sample) in input {
        series
            .entry(BlockSeries(id.0))
            .or_default()
            .push(BlockSample {
                t_ns: sample.t_ns,
                value: sample.value,
            });
    }
    let min = input.iter().map(|(_, sample)| sample.t_ns).min().unwrap();
    let max = input.iter().map(|(_, sample)| sample.t_ns).max().unwrap();
    let mut image = b"BSEG\x01\x00\x00\x00".to_vec();
    image.extend(min.to_le_bytes());
    image.extend(max.to_le_bytes());
    image.extend((series.len() as u32).to_le_bytes());
    image.extend(crc32c(&image).to_le_bytes());
    let mut directory = Vec::new();
    for (series_id, samples) in series {
        let block = encode_block(series_id, &samples).unwrap();
        let entry = DirectoryEntry {
            series_id,
            sample_count: samples.len() as u32,
            min_t_ns: samples[0].t_ns,
            max_t_ns: samples.last().unwrap().t_ns,
            offset: image.len() as u32,
            len: block.len() as u32,
        };
        image.extend(block);
        directory.extend(entry.to_bytes());
    }
    let index_offset = image.len() as u64;
    image.extend(&directory);
    image.extend(index_offset.to_le_bytes());
    image.extend(crc32c(&directory).to_le_bytes());
    image.extend(b"GESB");
    image
}

fn row(series: u32, timestamp: i64, value: f64) -> [u8; 20] {
    let mut bytes = [0; 20];
    bytes[..4].copy_from_slice(&series.to_le_bytes());
    bytes[4..12].copy_from_slice(&timestamp.to_le_bytes());
    bytes[12..].copy_from_slice(&value.to_bits().to_le_bytes());
    bytes
}

fn run_range(dir: &Path, start: &str, end: &str, series: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_blackbox-cli"));
    command.args(["range", dir.to_str().unwrap(), start, end]);
    command.args(series);
    command.output().unwrap()
}

fn replay_rows(
    segment: &[u8],
    wal: &[u8],
    channels: &[u32],
    start_ns: i64,
    end_ns: i64,
) -> Vec<u8> {
    let view = IndexedSegmentView::open(segment).unwrap();
    let mut sources = Vec::new();
    for &id in channels {
        let mut samples = Vec::new();
        for sample in view.scan_series(BlockSeries(id), start_ns, end_ns).unwrap() {
            let sample = sample.unwrap();
            samples.push(Ok::<_, ()>(BlockSample {
                t_ns: sample.t_ns,
                value: sample.value,
            }));
        }
        let mut offset = WAL_HEADER_LEN;
        while offset < wal.len() {
            let (series, sample, consumed) = decode_sample(&wal[offset..], offset as u64).unwrap();
            if series.0 == id && sample.t_ns >= start_ns && sample.t_ns <= end_ns {
                samples.push(Ok(BlockSample {
                    t_ns: sample.t_ns,
                    value: sample.value,
                }));
            }
            offset += consumed;
        }
        sources.push((BlockSeries(id), samples.into_iter()));
    }
    let mut out = Vec::new();
    for item in merge(sources).unwrap() {
        let (series, sample) = item.unwrap();
        out.extend(row(series.0, sample.t_ns, sample.value));
    }
    out
}

fn sample(t_ns: i64, value: f64) -> Sample {
    Sample { t_ns, value }
}

#[test]
fn streams_two_channels_across_head_and_segment_against_replay() {
    let fixture = Fixture::create();
    let sealed = [
        (SeriesId(3), sample(5, 0.5)),
        (SeriesId(3), sample(10, 1.0)),
        (SeriesId(7), sample(10, 2.0)),
        (SeriesId(9), sample(10, 9.0)),
        (SeriesId(3), sample(20, 3.0)),
        (SeriesId(7), sample(20, 4.0)),
    ];
    let head = [
        (SeriesId(3), sample(20, 5.0)),
        (SeriesId(7), sample(30, 6.0)),
        (SeriesId(3), sample(30, 7.0)),
        (SeriesId(9), sample(30, 8.0)),
        (SeriesId(3), sample(40, 8.5)),
    ];
    let segment_path = fixture.0.join("sealed.seg");
    let wal_path = fixture.0.join("ingest.wal");
    write_segment(&segment_path, &sealed);
    write_wal(&wal_path, &head);
    let expected = replay_rows(
        &fs::read(&segment_path).unwrap(),
        &fs::read(&wal_path).unwrap(),
        &[3, 7],
        10,
        30,
    );
    let output = run_range(&fixture.0, "10", "30", &["3", "7"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(output.stdout, expected);
    assert!(!expected.is_empty());
}

#[test]
fn rejects_inverted_bounds_before_writing_output() {
    let fixture = Fixture::create();
    write_segment(
        &fixture.0.join("sealed.seg"),
        &[(SeriesId(3), sample(10, 1.0))],
    );
    write_wal(
        &fixture.0.join("ingest.wal"),
        &[(SeriesId(3), sample(20, 2.0))],
    );
    let output = run_range(&fixture.0, "30", "10", &["3", "7"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("query start 30 exceeds end 10"), "{stderr}");
}

#[test]
fn closed_output_pipe_exits_cleanly() {
    let fixture = Fixture::create();
    write_segment(
        &fixture.0.join("sealed.seg"),
        &[(SeriesId(3), sample(10, 1.0))],
    );
    write_wal(
        &fixture.0.join("ingest.wal"),
        &[(SeriesId(3), sample(20, 2.0))],
    );
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let child = Command::new(env!("CARGO_BIN_EXE_blackbox-cli"))
        .args(["range", fixture.0.to_str().unwrap(), "10", "20", "3"])
        .stdout(writer)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
}

#[test]
fn streams_two_segments_in_timestamp_order_when_names_sort_against_time() {
    let fixture = Fixture::create();
    write_segment(&fixture.0.join("a.seg"), &[(SeriesId(3), sample(20, 2.0))]);
    write_segment(&fixture.0.join("z.seg"), &[(SeriesId(3), sample(10, 1.0))]);
    let mut expected = Vec::new();
    expected.extend(row(3, 10, 1.0));
    expected.extend(row(3, 20, 2.0));
    let output = run_range(&fixture.0, "10", "20", &["3"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(output.stdout, expected);
}

fn write_marked_wal(dir: &Path, closing: fn(&SealMark) -> Option<SealMark>) {
    let path = dir.join("ingest.wal");
    write_wal(&path, &[(SeriesId(1), sample(100, 1.0))]);
    let file = fs::File::options().read(true).append(true).open(path);
    let mut log = LockedWal::lock(file.unwrap()).unwrap();
    let mut wal = WalAppender::open(&mut log).unwrap();
    let begin = SealMark::begin(4, 0xdead_beef, b"g1.seg").unwrap();
    wal.append_mark(&begin).unwrap();
    if let Some(mark) = closing(&begin) {
        wal.append_mark(&mark).unwrap();
    }
    wal.append(SeriesId(1), sample(101, 2.0)).unwrap();
}

#[test]
fn drops_samples_covered_by_a_committed_seal() {
    let fixture = Fixture::create();
    write_marked_wal(&fixture.0, |begin| Some(begin.committed()));
    let output = run_range(&fixture.0, "0", "200", &["1"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(output.stdout, row(1, 101, 2.0));
}

#[test]
fn keeps_samples_of_an_aborted_seal() {
    let fixture = Fixture::create();
    write_marked_wal(&fixture.0, |begin| Some(begin.aborted()));
    let output = run_range(&fixture.0, "0", "200", &["1"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(output.stdout, [row(1, 100, 1.0), row(1, 101, 2.0)].concat());
}

#[test]
fn refuses_an_unresolved_seal_by_name() {
    let fixture = Fixture::create();
    write_marked_wal(&fixture.0, |_| None);
    let output = run_range(&fixture.0, "0", "200", &["1"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unresolved seal of g1.seg at offset 42"),
        "{stderr}"
    );
}

#[test]
fn refuses_a_mark_that_closes_no_open_seal() {
    let fixture = Fixture::create();
    write_marked_wal(&fixture.0, |_| {
        SealMark::begin(5, 0, b"g1.seg").map(|other| other.committed())
    });
    let output = run_range(&fixture.0, "0", "200", &["1"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("closes no open seal"), "{stderr}");
}

fn lock_wal(dir: &Path) -> LockedWal {
    let mut options = fs::OpenOptions::new();
    let file = options.read(true).write(true).open(dir.join("ingest.wal"));
    LockedWal::lock(file.unwrap()).unwrap()
}

/// Fails the committed mark of a seal into `g1.seg`, then retries it into `retry`.
fn retried_seal(fail_at: usize, retry: &str) -> (Fixture, Output) {
    let fixture = Fixture::create();
    write_wal(&fixture.0.join("ingest.wal"), &[]);
    let engine = Engine::new(Head::new(2, 8));
    let image = segment_image(&[(SeriesId(1), sample(100, 1.0))]);
    let mut log = RecordingIo::new(lock_wal(&fixture.0));
    // The opening read, the sample and the begin mark come first.
    let kind = std::io::ErrorKind::Other;
    log.inject(fail_at, InjectedFault::Fail { kind });
    let mut wal = WalAppender::open(&mut log).unwrap();
    engine
        .append(&mut wal, SeriesId(1), sample(100, 1.0))
        .unwrap();
    let first = fixture.0.join("g1.seg");
    let failed = engine.seal_file_checkpointed(&mut wal, &first, image.clone());
    assert!(failed.is_err());
    drop(log);
    let mut file = lock_wal(&fixture.0);
    let mut wal = WalAppender::open(&mut file).unwrap();
    let second = fixture.0.join(retry);
    engine
        .seal_file_checkpointed(&mut wal, &second, image)
        .unwrap();
    let output = run_range(&fixture.0, "0", "200", &["1"]);
    (fixture, output)
}

#[test]
fn refuses_a_segment_that_was_sealed_again_under_another_name() {
    let (_fixture, output) = retried_seal(5, "g2.seg");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("g1.seg"), "{stderr}");
}

#[test]
fn reads_a_seal_retried_under_the_same_name_once() {
    let (_fixture, output) = retried_seal(5, "g1.seg");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(output.stdout, row(1, 100, 1.0));
}

#[test]
fn refuses_a_committed_mark_that_was_not_synced_and_retried_elsewhere() {
    // Call 6 is the sync of the committed mark, so the mark itself is written.
    let (_fixture, output) = retried_seal(6, "g2.seg");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("g1.seg"), "{stderr}");
}

/// Appends the times 1 to 300 and seals each into its own segment.
fn append_and_seal(dir: &Path, appended: &AtomicI64) {
    let engine = Engine::new(Head::new(2, 8));
    let mut file = lock_wal(dir);
    let mut wal = WalAppender::open(&mut file).unwrap();
    for t in 1..=300 {
        engine
            .append(&mut wal, SeriesId(1), sample(t, 1.0))
            .unwrap();
        appended.store(t, Ordering::SeqCst);
        let image = segment_image(&[(SeriesId(1), sample(t, 1.0))]);
        let path = dir.join(format!("g{t}.seg"));
        engine
            .seal_file_checkpointed(&mut wal, &path, image)
            .unwrap();
    }
}

#[test]
fn a_read_during_seals_keeps_every_acknowledged_sample() {
    let fixture = Fixture::create();
    write_wal(&fixture.0.join("ingest.wal"), &[]);
    let appended = Arc::new(AtomicI64::new(0));
    let (dir, counter) = (fixture.0.clone(), Arc::clone(&appended));
    let writer = std::thread::spawn(move || append_and_seal(&dir, &counter));
    while !writer.is_finished() {
        let acknowledged = appended.load(Ordering::SeqCst);
        let output = run_range(&fixture.0, "0", "1000", &["1"]);
        // A read that finds a seal open is refused.
        if output.status.code() == Some(1) {
            continue;
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(0), "{stderr}");
        let times: Vec<_> = output
            .stdout
            .chunks(20)
            .map(|row| i64::from_le_bytes(row[4..12].try_into().unwrap()))
            .filter(|&t| t <= acknowledged)
            .collect();
        assert_eq!(times, (1..=acknowledged).collect::<Vec<_>>());
    }
    writer.join().unwrap();
}

#[test]
fn a_read_finishes_while_seals_continue() {
    let fixture = Fixture::create();
    write_wal(&fixture.0.join("ingest.wal"), &[]);
    let sealed = Arc::new(AtomicI64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let (dir, counter, stopped) = (fixture.0.clone(), Arc::clone(&sealed), Arc::clone(&stop));
    let writer = std::thread::spawn(move || {
        let engine = Engine::new(Head::new(2, 8));
        let mut file = lock_wal(&dir);
        let mut wal = WalAppender::open(&mut file).unwrap();
        for t in 1.. {
            if stopped.load(Ordering::SeqCst) {
                break;
            }
            engine
                .append(&mut wal, SeriesId(1), sample(t, 1.0))
                .unwrap();
            let image = segment_image(&[(SeriesId(1), sample(t, 1.0))]);
            let path = dir.join(format!("g{t}.seg"));
            engine
                .seal_file_checkpointed(&mut wal, &path, image)
                .unwrap();
            counter.store(t, Ordering::SeqCst);
        }
    });
    while sealed.load(Ordering::SeqCst) < 2000 && !writer.is_finished() {
        std::thread::yield_now();
    }
    let (send, receive) = mpsc::channel();
    let dir = fixture.0.clone();
    let end = i64::MAX.to_string();
    let read = std::thread::spawn(move || send.send(run_range(&dir, "0", &end, &["1"])));
    let received = receive.recv_timeout(Duration::from_secs(60));
    stop.store(true, Ordering::SeqCst);
    writer.join().unwrap();
    read.join().unwrap().unwrap();
    let output = received.expect("the read waited for the writer");
    // A read that finds a seal open is refused.
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() || stderr.contains("unresolved seal"),
        "{stderr}"
    );
}

#[test]
fn a_read_survives_the_removal_of_old_segments() {
    let fixture = Fixture::create();
    let image = |t| segment_image(&[(SeriesId(1), sample(t, 1.0))]);
    for t in 1..=600 {
        fs::write(fixture.0.join(format!("g{t}.seg")), image(t)).unwrap();
    }
    let dir = fixture.0.clone();
    let remover = std::thread::spawn(move || {
        for t in 1..=500 {
            fs::remove_file(dir.join(format!("g{t}.seg"))).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    });
    while !remover.is_finished() {
        let output = run_range(&fixture.0, "501", "600", &["1"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(0), "{stderr}");
        assert_eq!(output.stdout.len(), 100 * 20);
    }
    remover.join().unwrap();
}

#[cfg(unix)]
#[test]
fn refuses_a_segment_path_that_exists_but_cannot_be_read() {
    let fixture = Fixture::create();
    let link = fixture.0.join("x.seg");
    std::os::unix::fs::symlink(fixture.0.join("missing"), link).unwrap();
    let output = run_range(&fixture.0, "0", "200", &["1"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("No such file or directory"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn a_read_does_not_keep_the_image_of_a_reused_name() {
    let fixture = Fixture::create();
    let at = |name: &str| fixture.0.join(name);
    let one = |t| (SeriesId(1), sample(t, 1.0));
    write_segment(&at("a.seg"), &[one(1)]);
    let made = Command::new("mkfifo").arg(at("b.seg")).status().unwrap();
    assert!(made.success());
    write_segment(&at("c.seg"), &[one(3)]);
    let dir = fixture.0.clone();
    let read = std::thread::spawn(move || run_range(&dir, "1", "9", &["1"]));
    // This open returns once the reader has read a.seg and opened b.seg.
    let mut options = fs::OpenOptions::new();
    let mut pipe = options.write(true).open(at("b.seg")).unwrap();
    // The three segments are merged into d.seg, then a new one is named a.seg.
    write_segment(&at("d.seg"), &[one(1), one(2), one(3)]);
    for name in ["a.seg", "b.seg", "c.seg"] {
        fs::remove_file(at(name)).unwrap();
    }
    write_segment(&at("a.seg"), &[one(4)]);
    std::io::Write::write_all(&mut pipe, &segment_image(&[one(2)])).unwrap();
    drop(pipe);
    let output = read.join().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(output.stdout, [1, 2, 3, 4].map(|t| row(1, t, 1.0)).concat());
}

#[cfg(unix)]
#[test]
fn a_read_finds_a_replacement_published_after_the_listing() {
    let fixture = Fixture::create();
    let at = |name: &str| fixture.0.join(name);
    let made = Command::new("mkfifo").arg(at("a.seg")).status().unwrap();
    assert!(made.success());
    write_segment(&at("b.seg"), &[(SeriesId(1), sample(2, 2.0))]);
    let dir = fixture.0.clone();
    let read = std::thread::spawn(move || run_range(&dir, "1", "2", &["1"]));
    // This open returns once the reader has listed the directory and opened a.seg.
    let mut options = fs::OpenOptions::new();
    let mut pipe = options.write(true).open(at("a.seg")).unwrap();
    // a.seg and b.seg are merged into c.seg.
    let merged = [(SeriesId(1), sample(1, 9.0)), (SeriesId(1), sample(2, 9.0))];
    write_segment(&at("c.seg"), &merged);
    fs::remove_file(at("a.seg")).unwrap();
    fs::remove_file(at("b.seg")).unwrap();
    let image = segment_image(&[(SeriesId(1), sample(1, 1.0))]);
    std::io::Write::write_all(&mut pipe, &image).unwrap();
    drop(pipe);
    let output = read.join().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(output.stdout, [row(1, 1, 9.0), row(1, 2, 9.0)].concat());
}

#[cfg(unix)]
#[test]
fn a_read_does_not_miss_a_merge_when_an_unread_name_is_reused() {
    let fixture = Fixture::create();
    let at = |name: &str| fixture.0.join(name);
    let one = |t| (SeriesId(1), sample(t, 1.0));
    let made = Command::new("mkfifo").arg(at("a.seg")).status().unwrap();
    assert!(made.success());
    write_segment(&at("b.seg"), &[one(2)]);
    let dir = fixture.0.clone();
    let read = std::thread::spawn(move || run_range(&dir, "1", "9", &["1"]));
    // This open returns once the reader has listed the directory and opened a.seg.
    let mut options = fs::OpenOptions::new();
    let mut pipe = options.write(true).open(at("a.seg")).unwrap();
    // a.seg and b.seg are merged into c.seg, then a new segment is named b.seg.
    write_segment(&at("c.seg"), &[one(1), one(2)]);
    fs::remove_file(at("a.seg")).unwrap();
    fs::remove_file(at("b.seg")).unwrap();
    write_segment(&at("b.seg"), &[one(4)]);
    std::io::Write::write_all(&mut pipe, &segment_image(&[one(1)])).unwrap();
    drop(pipe);
    let output = read.join().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(output.stdout, [1, 2, 4].map(|t| row(1, t, 1.0)).concat());
}

#[test]
fn a_read_after_compaction_returns_each_sample_once() {
    use blackbox_engine::compaction::plan_compaction;
    let fixture = Fixture::create();
    let at = |name: &str| fixture.0.join(name);
    let engine = Engine::new(Head::new(2, 8));
    write_wal(&at("ingest.wal"), &[]);
    let mut file = lock_wal(&fixture.0);
    let mut wal = WalAppender::open(&mut file).unwrap();
    for (name, level, value) in [("z.seg", 0, 1.0), ("a.seg", 1, 4.0)] {
        let input = (SeriesId(1), sample(2, value));
        engine.append(&mut wal, input.0, input.1).unwrap();
        engine
            .seal_file_at_level(&at(name), segment_image(&[input]), level)
            .unwrap();
    }
    drop(wal);
    drop(file);
    // The samples are in the segments; the log only gave them to the engine.
    fs::remove_file(at("ingest.wal")).unwrap();
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let both = segment_image(&[(SeriesId(1), sample(2, 1.0)), (SeriesId(1), sample(2, 4.0))]);
    assert_eq!(run_range(&fixture.0, "0", "9", &["1"]).stdout.len(), 40);
    engine
        .compact_file(&pinned, &plan, &at("c.seg"), both)
        .unwrap();
    assert_eq!(run_range(&fixture.0, "0", "9", &["1"]).stdout.len(), 40);
}

#[test]
fn a_read_leaves_out_retired_segments_and_what_they_replaced() {
    use blackbox_engine::{compaction::plan_compaction, retention::RetentionPolicy};
    let fixture = Fixture::create();
    let at = |name: &str| fixture.0.join(name);
    let engine = Engine::new(Head::new(2, 8));
    write_wal(&at("ingest.wal"), &[]);
    let mut file = lock_wal(&fixture.0);
    let mut wal = WalAppender::open(&mut file).unwrap();
    let one = |t_ns| (SeriesId(1), sample(t_ns, 1.0));
    for (name, level, t_ns) in [("a.seg", 0, 1), ("b.seg", 1, 1), ("c.seg", 3, 3)] {
        engine.append(&mut wal, SeriesId(1), one(t_ns).1).unwrap();
        engine
            .seal_file_at_level(&at(name), segment_image(&[one(t_ns)]), level)
            .unwrap();
    }
    drop(wal);
    drop(file);
    fs::remove_file(at("ingest.wal")).unwrap();
    let rows = || run_range(&fixture.0, "0", "9", &["1"]).stdout;
    // a.seg and b.seg become d.seg, and stay on disk behind the older snapshot.
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let merged = segment_image(&[one(1), one(1)]);
    engine
        .compact_file(&pinned, &plan, &at("d.seg"), merged)
        .unwrap();
    let policy = RetentionPolicy {
        max_age_ns: Some(0),
        max_bytes: None,
    };

    assert_eq!(engine.expire(policy, 3).unwrap(), 1);

    assert!(at("a.seg").exists() && at("d.seg").exists());
    assert_eq!(rows(), row(1, 3, 1.0));
}

#[cfg(unix)]
#[test]
fn a_read_returns_each_sample_once_when_an_output_is_removed() {
    use blackbox_engine::compaction::plan_compaction;
    let fixture = Fixture::create();
    let at = |name: &str| fixture.0.join(name);
    let engine = Engine::new(Head::new(2, 8));
    write_wal(&at("ingest.wal"), &[]);
    let mut file = lock_wal(&fixture.0);
    let mut wal = WalAppender::open(&mut file).unwrap();
    for (name, level, value) in [("z.seg", 0, 1.0), ("a.seg", 1, 4.0)] {
        let input = (SeriesId(1), sample(2, value));
        engine.append(&mut wal, input.0, input.1).unwrap();
        let image = segment_image(&[input]);
        engine.seal_file_at_level(&at(name), image, level).unwrap();
    }
    drop(wal);
    drop(file);
    fs::remove_file(at("ingest.wal")).unwrap();
    // The held snapshot keeps the inputs on disk after the compaction.
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let both = segment_image(&[(SeriesId(1), sample(2, 1.0)), (SeriesId(1), sample(2, 4.0))]);
    engine
        .compact_file(&pinned, &plan, &at("c.seg"), both)
        .unwrap();
    let made = Command::new("mkfifo").arg(at("y.seg")).status().unwrap();
    assert!(made.success());
    let dir = fixture.0.clone();
    let read = std::thread::spawn(move || run_range(&dir, "0", "9", &["1"]));
    // This open returns once the reader has read c.seg and opened y.seg.
    let mut options = fs::OpenOptions::new();
    let mut pipe = options.write(true).open(at("y.seg")).unwrap();
    fs::remove_file(at("c.seg")).unwrap();
    fs::remove_file(at("c.seg.replaces")).unwrap();
    let image = segment_image(&[(SeriesId(1), sample(100, 1.0))]);
    std::io::Write::write_all(&mut pipe, &image).unwrap();
    drop(pipe);
    let output = read.join().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(output.stdout.len(), 40);
}

#[cfg(unix)]
#[test]
fn a_read_leaves_out_a_retired_segment_that_is_removed_during_the_read() {
    use blackbox_engine::retention::RetentionPolicy;
    let fixture = Fixture::create();
    let at = |name: &str| fixture.0.join(name);
    let engine = Engine::new(Head::new(2, 8));
    write_wal(&at("ingest.wal"), &[]);
    let mut file = lock_wal(&fixture.0);
    let mut wal = WalAppender::open(&mut file).unwrap();
    engine
        .append(&mut wal, SeriesId(1), sample(1, 1.0))
        .unwrap();
    let image = segment_image(&[(SeriesId(1), sample(1, 1.0))]);
    engine.seal_file_at_level(&at("a.seg"), image, 0).unwrap();
    drop(wal);
    drop(file);
    fs::remove_file(at("ingest.wal")).unwrap();
    let policy = RetentionPolicy {
        max_age_ns: Some(0),
        max_bytes: None,
    };
    assert_eq!(engine.expire(policy, 3).unwrap(), 1);
    assert!(at("a.seg.retired").exists());
    let made = Command::new("mkfifo").arg(at("y.seg")).status().unwrap();
    assert!(made.success());
    let dir = fixture.0.clone();
    let read = std::thread::spawn(move || run_range(&dir, "0", "99", &["1"]));
    // This open returns once the reader has read a.seg and opened y.seg.
    let mut options = fs::OpenOptions::new();
    let mut pipe = options.write(true).open(at("y.seg")).unwrap();
    engine.retry_retired().unwrap();
    assert!(!at("a.seg").exists() && !at("a.seg.retired").exists());
    let image = segment_image(&[(SeriesId(1), sample(200, 1.0))]);
    std::io::Write::write_all(&mut pipe, &image).unwrap();
    drop(pipe);
    let output = read.join().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
}

#[test]
fn a_read_finishes_while_old_segments_are_slowly_removed() {
    let fixture = Fixture::create();
    for t in 1..=6000 {
        let path = fixture.0.join(format!("g{t}.seg"));
        write_segment(&path, &[(SeriesId(1), sample(t, 1.0))]);
    }
    let dir = fixture.0.clone();
    let done = Arc::new(AtomicBool::new(false));
    let stop = done.clone();
    let remover = std::thread::spawn(move || {
        for t in (1..=500).take_while(|_| !stop.load(Ordering::Relaxed)) {
            fs::remove_file(dir.join(format!("g{t}.seg"))).unwrap();
            std::thread::sleep(Duration::from_millis(40));
        }
    });
    let output = run_range(&fixture.0, "4001", "6000", &["1"]);
    let waited = remover.is_finished();
    done.store(true, Ordering::Relaxed);
    remover.join().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stdout.len(), 2000 * 20);
    assert!(!waited, "the read waited for the removals");
}

#[cfg(unix)]
#[test]
fn a_read_starts_over_when_an_output_is_removed_before_its_list_is_read() {
    use blackbox_engine::compaction::plan_compaction;
    let fixture = Fixture::create();
    let at = |name: &str| fixture.0.join(name);
    let engine = Engine::new(Head::new(2, 8));
    write_wal(&at("ingest.wal"), &[]);
    let mut file = lock_wal(&fixture.0);
    let mut wal = WalAppender::open(&mut file).unwrap();
    for (name, level, value) in [("z.seg", 0, 1.0), ("a.seg", 1, 4.0)] {
        let input = (SeriesId(1), sample(2, value));
        engine.append(&mut wal, input.0, input.1).unwrap();
        let image = segment_image(&[input]);
        engine.seal_file_at_level(&at(name), image, level).unwrap();
    }
    drop(wal);
    drop(file);
    fs::remove_file(at("ingest.wal")).unwrap();
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let both = segment_image(&[(SeriesId(1), sample(2, 1.0)), (SeriesId(1), sample(2, 4.0))]);
    engine
        .compact_file(&pinned, &plan, &at("c.seg"), both.clone())
        .unwrap();
    // A pipe in place of the output stops the reader inside the read of c.seg.
    fs::remove_file(at("c.seg")).unwrap();
    let made = Command::new("mkfifo").arg(at("c.seg")).status().unwrap();
    assert!(made.success());
    let dir = fixture.0.clone();
    let read = std::thread::spawn(move || run_range(&dir, "0", "9", &["1"]));
    let mut options = fs::OpenOptions::new();
    let mut pipe = options.write(true).open(at("c.seg")).unwrap();
    fs::remove_file(at("c.seg")).unwrap();
    fs::remove_file(at("c.seg.replaces")).unwrap();
    std::io::Write::write_all(&mut pipe, &both).unwrap();
    drop(pipe);
    let output = read.join().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(output.stdout.len(), 40);
}
