use blackbox_engine::{compaction::plan_compaction, engine::Engine, tombstone::TimeRange};
use blackbox_segment::directory::DirectoryEntry;
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

mod common;

const SERIES: SeriesId = SeriesId(3);

fn encode_entry(block: &[(i64, f64)], offset: u32) -> (DirectoryEntry, Vec<u8>) {
    common::encode_entry(SERIES.0, block, offset)
}

fn image(blocks: &[&[(i64, f64)]]) -> Vec<u8> {
    common::image(
        &blocks
            .iter()
            .map(|&block| (SERIES.0, block))
            .collect::<Vec<_>>(),
    )
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "blackbox-tombstone-{}-{}",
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

fn replay(snapshot: &blackbox_engine::snapshot::Snapshot) -> Vec<(i64, u64)> {
    snapshot
        .scan(SERIES, i64::MIN, i64::MAX)
        .unwrap()
        .into_iter()
        .map(|sample| (sample.t_ns, sample.value.to_bits()))
        .collect()
}

#[test]
fn encodes_fixture_blocks_with_inclusive_bounds() {
    let (entry, encoded) = encode_entry(&[(1, 1.0), (3, 4.0)], 32);
    assert_eq!(entry.min_t_ns, 1);
    assert_eq!(entry.max_t_ns, 3);
    assert_eq!(entry.offset, 32);
    assert_eq!(entry.len, encoded.len() as u32);
    assert!(image(&[&[(1, 1.0), (3, 4.0)]]).starts_with(b"BSEG"));
    assert!(Fixture::new().0.is_dir());
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    fixture.seal(&engine, "one.seg", 0, &[(1, 1.0)]);
    assert!(fixture.0.join("one.seg").exists());
}

#[test]
fn compaction_cannot_resurrect_a_deleted_range_from_a_lower_level() {
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    fixture.seal(&engine, "mid.seg", 1, &[(1, 1.0), (2, 2.0)]);
    fixture.seal(&engine, "deep.seg", 2, &[(2, 9.0)]);
    fixture.seal(&engine, "top.seg", 0, &[(2, 3.0), (3, 4.0)]);
    engine.delete_range(2, 2).unwrap();
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    engine
        .compact_file(
            &pinned,
            &plan,
            &fixture.0.join("out.seg"),
            image(&[&[(1, 1.0), (3, 4.0)]]),
        )
        .unwrap();
    let next = engine.snapshot().unwrap();
    assert_eq!(
        replay(&next),
        [(1, 1.0f64.to_bits()), (3, 4.0f64.to_bits())]
    );
    assert_eq!(
        next.deletion_ranges(),
        [TimeRange {
            start_ns: 2,
            end_ns: 2
        }]
    );
}

#[test]
fn keeps_a_tombstone_while_an_older_snapshot_observes_covered_data() {
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    fixture.seal(&engine, "mid.seg", 1, &[(1, 1.0), (2, 2.0)]);
    fixture.seal(&engine, "top.seg", 0, &[(2, 3.0), (3, 4.0)]);
    let older = engine.snapshot().unwrap();
    engine.delete_range(2, 2).unwrap();
    assert_eq!(
        replay(&older),
        [
            (1, 1.0f64.to_bits()),
            (2, 2.0f64.to_bits()),
            (2, 3.0f64.to_bits()),
            (3, 4.0f64.to_bits())
        ]
    );
    let pinned = engine.snapshot().unwrap();
    assert_eq!(
        replay(&pinned),
        [(1, 1.0f64.to_bits()), (3, 4.0f64.to_bits())]
    );
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    engine
        .compact_file(
            &pinned,
            &plan,
            &fixture.0.join("out.seg"),
            image(&[&[(1, 1.0), (3, 4.0)]]),
        )
        .unwrap();
    drop(pinned);
    assert_eq!(engine.reclaim_tombstones().unwrap(), 0);
    assert_eq!(engine.snapshot().unwrap().deletion_ranges().len(), 1);
    drop(older);
    engine.retry_retired().unwrap();
    assert_eq!(engine.reclaim_tombstones().unwrap(), 1);
    let next = engine.snapshot().unwrap();
    assert!(next.deletion_ranges().is_empty());
    assert_eq!(
        replay(&next),
        [(1, 1.0f64.to_bits()), (3, 4.0f64.to_bits())]
    );
}
