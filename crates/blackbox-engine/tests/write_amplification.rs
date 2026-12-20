use blackbox_engine::{
    compaction::{plan_compaction, PublishCompactionError},
    engine::Engine,
    seal::{Destination, FileSeal, SealError, SealStorage},
    snapshot::Snapshot,
};
use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
    views::IndexedSegmentView,
};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};

const SERIES: SeriesId = SeriesId(3);
const PAYLOAD_BYTES: u64 = 16;
const FLUSH_A: &[(i64, f64)] = &[(1, 1.0), (2, 2.0), (3, 3.0)];
const FLUSH_B: &[(i64, f64)] = &[(3, 30.0), (4, 4.0), (5, 5.0)];
const FLUSH_C: &[(i64, f64)] = &[(5, 50.0), (6, 6.0), (7, 7.0)];
const FLUSH_D: &[(i64, f64)] = &[(7, 70.0), (8, 8.0)];
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

fn encode_entry(block: &[(i64, f64)], offset: u32) -> (DirectoryEntry, Vec<u8>) {
    let series_id = BlockSeries(SERIES.0);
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
            "blackbox-write-amp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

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

    fn seal(&self, engine: &Engine, name: &str, level: u32, samples: &[(i64, f64)]) {
        self.append(engine, samples);
        engine
            .seal_file_at_level(&self.0.join(name), image(&[samples]), level)
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Originals(Vec<(PathBuf, Vec<u8>)>);

impl Originals {
    fn retain(&mut self, path: &Path) {
        self.0.push((path.to_path_buf(), fs::read(path).unwrap()));
    }

    fn check(&self) {
        for (path, bytes) in &self.0 {
            if path.exists() {
                assert_eq!(fs::read(path).unwrap(), *bytes);
            }
        }
    }
}

fn payload_bytes(history: &[&[(i64, f64)]]) -> u64 {
    history
        .iter()
        .map(|flush| flush.len() as u64 * PAYLOAD_BYTES)
        .sum()
}

fn read_series(path: &Path) -> Vec<(i64, f64)> {
    let bytes = fs::read(path).unwrap();
    IndexedSegmentView::open(&bytes)
        .unwrap()
        .scan_series(BlockSeries(SERIES.0), i64::MIN, i64::MAX)
        .unwrap()
        .map(|sample| {
            let sample = sample.unwrap();
            (sample.t_ns, sample.value)
        })
        .collect()
}

fn compact(fixture: &Fixture, engine: &Engine, dest: &str) -> u64 {
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let selected: Vec<_> = plan
        .inputs
        .iter()
        .map(|input| input.sealed.path.to_path_buf())
        .collect();
    let merged: Vec<_> = inventory
        .iter()
        .filter(|segment| selected.iter().any(|path| path == segment.sealed.path))
        .flat_map(|segment| read_series(segment.sealed.path))
        .collect();
    let path = fixture.0.join(dest);
    engine
        .compact_file(&pinned, &plan, &path, image(&[&merged]))
        .unwrap();
    fs::metadata(path).unwrap().len()
}

fn replay_digest(snapshot: &Snapshot) -> u32 {
    let mut bytes = Vec::new();
    for sample in snapshot.scan(SERIES, i64::MIN, i64::MAX).unwrap() {
        bytes.extend(sample.t_ns.to_le_bytes());
        bytes.extend(sample.value.to_bits().to_le_bytes());
    }
    crc32c(&bytes)
}

struct InterruptRename(FileSeal);

impl SealStorage for InterruptRename {
    fn destination_path(&self) -> Option<&Path> {
        self.0.destination_path()
    }

    fn destination(&mut self, expected: &[u8]) -> io::Result<Destination> {
        self.0.destination(expected)
    }

    fn temporary(&mut self) -> io::Result<&mut dyn io::Write> {
        self.0.temporary()
    }

    fn sync_file(&mut self) -> io::Result<()> {
        self.0.sync_file()
    }

    fn rename(&mut self) -> io::Result<()> {
        Err(io::Error::other("interrupted before rename"))
    }

    fn sync_directory(&mut self) -> io::Result<()> {
        self.0.sync_directory()
    }
}

fn history_digest(history: &[&[(i64, f64)]]) -> u32 {
    let mut bytes = Vec::new();
    for flush in history {
        for &(t_ns, value) in *flush {
            bytes.extend(t_ns.to_le_bytes());
            bytes.extend(value.to_bits().to_le_bytes());
        }
    }
    crc32c(&bytes)
}

#[test]
fn encodes_write_amplification_fixture_blocks() {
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
    let engine = Engine::new(Default::default());
    fixture.seal(&engine, "one.seg", 0, &[(1, 1.0), (2, 2.0)]);
    assert_eq!(
        fs::read(fixture.0.join("one.seg")).unwrap(),
        image(&[&[(1, 1.0), (2, 2.0)]])
    );
    let mut originals = Originals(Vec::new());
    originals.retain(&fixture.0.join("one.seg"));
    originals.check();
}

#[test]
fn counts_original_payload_bytes_over_a_fixed_ingest_history() {
    let history = [FLUSH_A, FLUSH_B, FLUSH_C, FLUSH_D];
    assert_eq!(payload_bytes(&history), 11 * PAYLOAD_BYTES);
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    let mut originals = Originals(Vec::new());
    fixture.seal(&engine, "a.seg", 0, FLUSH_A);
    fixture.seal(&engine, "b.seg", 1, FLUSH_B);
    originals.retain(&fixture.0.join("a.seg"));
    originals.retain(&fixture.0.join("b.seg"));
    originals.check();
    assert_eq!(payload_bytes(&[FLUSH_A, FLUSH_B]), 6 * PAYLOAD_BYTES);
    assert_eq!(read_series(&fixture.0.join("a.seg")), FLUSH_A);
    assert_eq!(read_series(&fixture.0.join("b.seg")), FLUSH_B);
    let mut rewritten = compact(&fixture, &engine, "out1.seg");
    originals.check();
    fixture.seal(&engine, "c.seg", 0, FLUSH_C);
    originals.retain(&fixture.0.join("c.seg"));
    rewritten += compact(&fixture, &engine, "out2.seg");
    originals.check();
    fixture.seal(&engine, "d.seg", 0, FLUSH_D);
    originals.retain(&fixture.0.join("d.seg"));
    rewritten += compact(&fixture, &engine, "out3.seg");
    originals.check();
    let expected = ["out1.seg", "out2.seg", "out3.seg"]
        .into_iter()
        .map(|name| fs::metadata(fixture.0.join(name)).unwrap().len())
        .sum::<u64>();
    assert_eq!(rewritten, expected);
    assert_eq!(payload_bytes(&history), 11 * PAYLOAD_BYTES);
    assert_ne!(rewritten, payload_bytes(&history));
    assert_eq!(
        replay_digest(&engine.snapshot().unwrap()),
        history_digest(&history)
    );
}

#[test]
fn excludes_aborted_output_from_committed_totals() {
    let history = [FLUSH_A, FLUSH_B];
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    let mut originals = Originals(Vec::new());
    fixture.seal(&engine, "a.seg", 0, FLUSH_A);
    fixture.seal(&engine, "b.seg", 1, FLUSH_B);
    originals.retain(&fixture.0.join("a.seg"));
    originals.retain(&fixture.0.join("b.seg"));
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let merged: Vec<_> = inventory
        .iter()
        .flat_map(|segment| read_series(segment.sealed.path))
        .collect();
    let aborted = fixture.0.join("aborted.seg");
    let aborted_image = image(&[&merged]);
    let mut storage = InterruptRename(FileSeal::new(aborted.clone()));
    let mut committed = 0_u64;
    assert!(matches!(
        engine.compact_with(&pinned, &plan, &mut storage, aborted_image.clone()),
        Err(PublishCompactionError::Storage(SealError::Rename(_)))
    ));
    assert!(!aborted.exists());
    originals.check();
    let staging = aborted.with_extension("seg.tmp");
    let aborted_bytes = if staging.exists() {
        fs::metadata(&staging).unwrap().len()
    } else {
        aborted_image.len() as u64
    };
    assert!(aborted_bytes > 0);
    assert_eq!(committed, 0);
    committed += compact(&fixture, &engine, "out1.seg");
    originals.check();
    let successful = fs::metadata(fixture.0.join("out1.seg")).unwrap().len();
    assert_eq!(committed, successful);
    assert_ne!(committed, successful + aborted_bytes);
    assert_eq!(
        replay_digest(&engine.snapshot().unwrap()),
        history_digest(&history)
    );
}
