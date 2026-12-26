use blackbox_engine::{
    engine::{Engine, EngineError},
    head::Head,
};
use blackbox_segment::{blocks, directory::DirectoryEntry, footer::SegmentView};
use blackbox_wal::{crc32c, AppendIo, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{fs, path::PathBuf};

const ONE: SeriesId = SeriesId(1);

fn sample(t_ns: i64) -> Sample {
    Sample { t_ns, value: 1.0 }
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
fn seal_into(store: &Store, log: &mut impl AppendIo, times: &[i64]) -> Result<(), EngineError> {
    let engine = Engine::new(Head::new(2, 8));
    let mut wal = WalAppender::open(log).unwrap();
    for &t_ns in times {
        engine.append(&mut wal, ONE, sample(t_ns)).unwrap();
    }
    engine.seal_file_checkpointed(&mut wal, &store.file("g1.seg"), image(times))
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
        seal_into(&store, &mut store.wal(), times).unwrap();
        let log = fs::read(store.file("log.wal")).unwrap();
        let engine = Engine::reopen(Head::new(2, 8), vec![image(times)], &log).unwrap();
        assert_eq!(scan(&engine), times);
    }
}
