use blackbox_engine::{
    compaction::{plan_compaction, PublishCompactionError},
    engine::Engine,
    seal::{Destination, FileSeal, SealError, SealStorage},
};
use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
    views::IndexedSegmentView,
};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const SERIES: SeriesId = SeriesId(3);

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
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "blackbox-compact-{}-{}",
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

const FIRST: &[(i64, f64)] = &[(2, 1.0), (2, -0.0), (2, 3.0)];
const SECOND: &[(i64, f64)] = &[(2, 4.0)];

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

    fn seal(&self, engine: &Engine, name: &str, level: u32, samples: &[(i64, f64)]) {
        self.append(engine, samples);
        engine
            .seal_file_at_level(&self.0.join(name), image(&[samples]), level)
            .unwrap();
    }

    fn overlapping(&self) -> Engine {
        let engine = Engine::new(Default::default());
        self.seal(&engine, "z.seg", 0, FIRST);
        self.seal(&engine, "a.seg", 1, SECOND);
        engine
    }
}

fn replacement() -> Vec<u8> {
    image(&[&[FIRST, SECOND].concat()])
}

fn replay(snapshot: &blackbox_engine::snapshot::Snapshot) -> Vec<(i64, u64)> {
    snapshot
        .scan(SERIES, i64::MIN, i64::MAX)
        .unwrap()
        .into_iter()
        .map(|sample| (sample.t_ns, sample.value.to_bits()))
        .collect()
}

#[test]
fn rewrites_unequal_blocks_in_acknowledgment_order_and_pins_old_files() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    fixture.append(&engine, &[(3, 5.0)]);
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    assert_eq!(plan.inputs[0].sealed.path.file_name().unwrap(), "a.seg");

    let destination = fixture.0.join("output.seg");
    engine
        .compact_file(&pinned, &plan, &destination, replacement())
        .unwrap();
    assert_eq!(replay(&pinned), replay(&engine.snapshot().unwrap()));

    let persisted = fs::read(destination).unwrap();
    let indexed = IndexedSegmentView::open(&persisted).unwrap();
    let samples: Vec<_> = indexed
        .scan_series(BlockSeries(SERIES.0), i64::MIN, i64::MAX)
        .unwrap()
        .map(|sample| {
            let sample = sample.unwrap();
            (sample.t_ns, sample.value.to_bits())
        })
        .collect();
    assert_eq!(samples, replay(&pinned)[..4]);

    engine.retry_retired().unwrap();
    assert!(fixture.0.join("a.seg").exists());
    assert!(fixture.0.join("z.seg").exists());
    drop(pinned);
    engine.retry_retired().unwrap();
    assert!(!fixture.0.join("a.seg").exists());
    assert!(!fixture.0.join("z.seg").exists());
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

#[test]
fn interrupted_publication_preserves_inputs_and_can_retry() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let destination = fixture.0.join("interrupted.seg");
    let mut storage = InterruptRename(FileSeal::new(destination.clone()));
    assert!(matches!(
        engine.compact_with(&pinned, &plan, &mut storage, replacement()),
        Err(PublishCompactionError::Storage(SealError::Rename(_)))
    ));
    assert!(!destination.exists());
    assert_eq!(fs::read(fixture.0.join("z.seg")).unwrap(), image(&[FIRST]));
    assert_eq!(fs::read(fixture.0.join("a.seg")).unwrap(), image(&[SECOND]));
    let after = engine.snapshot().unwrap();
    assert_eq!(after.levels().unwrap(), inventory);
    assert_eq!(replay(&after), replay(&pinned));

    let retry = fixture.0.join("retry.seg");
    engine
        .compact_file(&pinned, &plan, &retry, replacement())
        .unwrap();
    assert_eq!(fs::read(retry).unwrap(), replacement());
    assert_eq!(replay(&engine.snapshot().unwrap()), replay(&pinned));
}

#[test]
fn rejects_reordered_and_stale_plans() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let mut plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let output = fixture.0.join("output.seg");
    plan.inputs.reverse();
    assert!(matches!(
        engine.compact_file(&pinned, &plan, &output, replacement()),
        Err(PublishCompactionError::InvalidPlan)
    ));
    plan.inputs.reverse();
    fixture.seal(&engine, "new.seg", 2, &[(3, 5.0)]);
    assert!(matches!(
        engine.compact_file(&pinned, &plan, &output, replacement()),
        Err(PublishCompactionError::StaleSnapshot)
    ));
    assert!(!output.exists());
}

#[test]
fn rejects_replacement_across_interleaved_samples_of_the_same_series() {
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    fixture.seal(&engine, "z.seg", 0, FIRST);
    fixture.seal(&engine, "unrelated.seg", 2, &[(2, 8.0)]);
    fixture.seal(&engine, "a.seg", 1, SECOND);
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let output = fixture.0.join("output.seg");
    assert!(matches!(
        engine.compact_file(&pinned, &plan, &output, replacement()),
        Err(PublishCompactionError::ReplayMismatch)
    ));
    assert!(!output.exists());
    assert_eq!(replay(&engine.snapshot().unwrap()), replay(&pinned));
}

#[test]
fn rejects_occupied_destinations_and_invalid_output() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let occupied = fixture.0.join("occupied.seg");
    fs::write(&occupied, replacement()).unwrap();
    for destination in [&occupied, &fixture.0.join("Z.seg")] {
        assert!(matches!(
            engine.compact_file(&pinned, &plan, destination, replacement()),
            Err(PublishCompactionError::Storage(SealError::Collision))
        ));
    }

    let fresh = fixture.0.join("fresh.seg");
    assert!(matches!(
        engine.compact_file(&pinned, &plan, &fresh, vec![0]),
        Err(PublishCompactionError::InvalidSegment(_))
    ));
    assert!(matches!(
        engine.compact_file(&pinned, &plan, &fresh, image(&[SECOND, FIRST])),
        Err(PublishCompactionError::ReplayMismatch)
    ));
    assert!(!fresh.exists());
    assert_eq!(fs::read(occupied).unwrap(), replacement());
    assert_eq!(replay(&engine.snapshot().unwrap()), replay(&pinned));
}

#[test]
fn accepts_an_interleaved_identical_sample_when_replay_is_preserved() {
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    fixture.seal(&engine, "z.seg", 0, FIRST);
    fixture.seal(&engine, "unrelated.seg", 2, SECOND);
    fixture.seal(&engine, "a.seg", 1, SECOND);
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    engine
        .compact_file(&pinned, &plan, &fixture.0.join("output.seg"), replacement())
        .unwrap();
    let next = engine.snapshot().unwrap();
    assert_eq!(replay(&next), replay(&pinned));
    let inventory = next.levels().unwrap();
    assert_eq!(inventory.len(), 2);
    assert_eq!(inventory[0].level, 1);
    assert_eq!(inventory[1].level, 2);
}
