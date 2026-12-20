use blackbox_engine::{engine::Engine, head::Head};
use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    fs,
    mem::size_of,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const SERIES_ID: u32 = 3;
const SERIES: SeriesId = SeriesId(SERIES_ID);
const SAMPLES_PER_SERIES: usize = 4;
const GENERATION_BYTES: usize = SAMPLES_PER_SERIES * size_of::<Sample>();
const BUFFER_LIMIT: usize = 4 * GENERATION_BYTES;
const CYCLES: i64 = 4;
const SEALED_FILE_BYTES: u64 = 123;

fn encode_entry(block: &[(i64, f64)], offset: u32) -> (DirectoryEntry, Vec<u8>) {
    let series_id = BlockSeries(SERIES_ID);
    let samples: Vec<_> = block
        .iter()
        .map(|&(t_ns, value)| BlockSample { t_ns, value })
        .collect();
    let encoded = encode_block(series_id, &samples).unwrap();
    (
        DirectoryEntry {
            series_id,
            sample_count: block.len() as u32,
            min_t_ns: block.first().unwrap().0,
            max_t_ns: block.last().unwrap().0,
            offset,
            len: encoded.len() as u32,
        },
        encoded,
    )
}

fn image(blocks: &[&[(i64, f64)]]) -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    let times = || {
        blocks
            .iter()
            .flat_map(|block| block.iter().map(|pair| pair.0))
    };
    bytes.extend(times().min().unwrap().to_le_bytes());
    bytes.extend(times().max().unwrap().to_le_bytes());
    bytes.extend((blocks.len() as u32).to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let mut index = Vec::new();
    for block in blocks {
        let (entry, encoded) = encode_entry(block, bytes.len() as u32);
        index.extend(entry.to_bytes());
        bytes.extend(encoded);
    }
    let offset = bytes.len() as u64;
    bytes.extend(&index);
    bytes.extend(offset.to_le_bytes());
    bytes.extend(crc32c(&index).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "blackbox-reader-pressure-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Fixture {
    fn append(&self, engine: &Engine, values: &[(i64, f64)]) {
        let path = self.0.join("head.wal");
        if !path.exists() {
            fs::write(
                &path,
                WalHeader {
                    flags: 0,
                    created_ns: 0,
                }
                .encode(),
            )
            .unwrap();
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        let mut backend = LockedWal::lock(file).unwrap();
        let mut wal = WalAppender::open(&mut backend).unwrap();
        for &(t_ns, value) in values {
            engine
                .append(&mut wal, SERIES, Sample { t_ns, value })
                .unwrap();
        }
    }

    fn seal(&self, engine: &Engine, name: &str, samples: &[(i64, f64)]) {
        engine
            .seal_file(&self.0.join(name), image(&[samples]))
            .unwrap();
    }
}

struct Originals(Vec<(PathBuf, Vec<u8>)>);

impl Originals {
    fn retain(&mut self, path: &Path) {
        self.0.push((path.to_path_buf(), fs::read(path).unwrap()));
    }

    fn check(&self) {
        for (path, bytes) in &self.0 {
            assert_eq!(fs::read(path).unwrap(), *bytes);
        }
    }
}

fn cycle_samples(cycle: i64) -> [(i64, f64); 3] {
    let base = cycle * 3;
    [(base + 1, 1.0), (base + 2, 2.0), (base + 3, 3.0)]
}

#[test]
fn encodes_reader_pressure_fixture_blocks() {
    let (entry, encoded) = encode_entry(&[(1, 1.0), (3, 3.0)], 32);
    assert_eq!(entry.min_t_ns, 1);
    assert_eq!(entry.max_t_ns, 3);
    assert_eq!(entry.offset, 32);
    assert_eq!(entry.len, encoded.len() as u32);
    assert_eq!(entry.series_id, BlockSeries(3));
    assert!(image(&[&[(1, 1.0), (3, 3.0)]]).starts_with(b"BSEG"));
    assert!(image(&[&[(1, 1.0), (3, 3.0)]]).ends_with(b"GESB"));
    assert!(Fixture::new().0.is_dir());
    let fixture = Fixture::new();
    let engine = Engine::new(Head::new(1, SAMPLES_PER_SERIES));
    fixture.append(&engine, &[(1, 1.0), (2, 2.0), (3, 3.0)]);
    assert_eq!(
        engine.snapshot().unwrap().scan(SERIES, 1, 3).unwrap().len(),
        3
    );
    fixture.seal(&engine, "one.seg", &[(1, 1.0), (2, 2.0), (3, 3.0)]);
    assert_eq!(
        fs::read(fixture.0.join("one.seg")).unwrap(),
        image(&[&[(1, 1.0), (2, 2.0), (3, 3.0)]])
    );
    let mut originals = Originals(Vec::new());
    originals.retain(&fixture.0.join("one.seg"));
    originals.check();
    assert_eq!(cycle_samples(0), [(1, 1.0), (2, 2.0), (3, 3.0)]);
}

#[test]
fn holds_and_releases_overlapping_snapshot_generations() {
    let fixture = Fixture::new();
    let engine = Engine::new(Head::new(1, SAMPLES_PER_SERIES));
    let first = cycle_samples(0);
    fixture.append(&engine, &first[..2]);
    let older = engine.snapshot().unwrap();
    fixture.append(&engine, &first[2..]);
    let newer = engine.snapshot().unwrap();
    assert_eq!(older.scan(SERIES, 1, 3).unwrap().len(), 2);
    assert_eq!(newer.scan(SERIES, 1, 3).unwrap().len(), 3);
    drop(older);
    assert_eq!(newer.scan(SERIES, 1, 3).unwrap().len(), 3);
    fixture.seal(&engine, "gen0.seg", &first);
    assert_eq!(newer.scan(SERIES, 1, 3).unwrap().len(), 3);
    let mut originals = Originals(Vec::new());
    originals.retain(&fixture.0.join("gen0.seg"));
    drop(newer);
    originals.check();
    assert_eq!(
        engine.snapshot().unwrap().scan(SERIES, 1, 3).unwrap().len(),
        3
    );
}

#[test]
fn reports_active_pinned_and_released_reserved_bytes() {
    let observer = Head::with_buffer_limit(1, SAMPLES_PER_SERIES, BUFFER_LIMIT);
    let engine = Engine::new(observer.clone());
    let fixture = Fixture::new();
    let mut originals = Originals(Vec::new());
    let mut released = Vec::new();
    let mut sealed_file_bytes = Vec::new();
    let mut cumulative_sealed = 0;
    for cycle in 0..CYCLES {
        let samples = cycle_samples(cycle);
        fixture.append(&engine, &samples[..2]);
        let active = observer.reserved_buffer_bytes();
        assert_eq!(active, GENERATION_BYTES);
        let older = engine.snapshot().unwrap();
        fixture.append(&engine, &samples[2..]);
        let newer = engine.snapshot().unwrap();
        let reserved_live = observer.reserved_buffer_bytes();
        assert_eq!(reserved_live, 2 * GENERATION_BYTES);
        let pinned = reserved_live - active;
        assert_eq!(pinned, GENERATION_BYTES);
        drop(older);
        fixture.seal(&engine, &format!("gen{cycle}.seg"), &samples);
        let sealed_path = fixture.0.join(format!("gen{cycle}.seg"));
        originals.retain(&sealed_path);
        let sealed_len = fs::metadata(&sealed_path).unwrap().len();
        assert_eq!(sealed_len, SEALED_FILE_BYTES);
        cumulative_sealed += sealed_len;
        sealed_file_bytes.push(cumulative_sealed);
        assert_eq!(observer.reserved_buffer_bytes(), GENERATION_BYTES);
        drop(newer);
        released.push(observer.reserved_buffer_bytes());
        originals.check();
    }
    assert_eq!(released, vec![0; CYCLES as usize]);
    assert_eq!(sealed_file_bytes, vec![123, 246, 369, 492]);
}

#[test]
fn holds_sealed_snapshot_across_next_seal() {
    let observer = Head::with_buffer_limit(1, SAMPLES_PER_SERIES, BUFFER_LIMIT);
    let engine = Engine::new(observer.clone());
    let fixture = Fixture::new();
    let mut originals = Originals(Vec::new());
    let first = cycle_samples(0);
    fixture.append(&engine, &first);
    fixture.seal(&engine, "gen0.seg", &first);
    originals.retain(&fixture.0.join("gen0.seg"));
    let held = engine.snapshot().unwrap();
    assert_eq!(held.scan(SERIES, 1, 12).unwrap().len(), 3);
    assert_eq!(observer.reserved_buffer_bytes(), 0);
    let second = cycle_samples(1);
    fixture.append(&engine, &second);
    fixture.seal(&engine, "gen1.seg", &second);
    originals.retain(&fixture.0.join("gen1.seg"));
    assert_eq!(held.scan(SERIES, 1, 12).unwrap().len(), 3);
    assert_eq!(observer.reserved_buffer_bytes(), 0);
    assert_eq!(
        engine
            .snapshot()
            .unwrap()
            .scan(SERIES, 1, 12)
            .unwrap()
            .len(),
        6
    );
    drop(held);
    assert_eq!(observer.reserved_buffer_bytes(), 0);
    originals.check();
}
