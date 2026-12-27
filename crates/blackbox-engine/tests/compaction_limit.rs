mod common;

use blackbox_engine::{
    compaction::{
        plan_compaction_output, CompactionDeferral, OutputCompaction, PublishCompactionError,
    },
    engine::Engine,
};
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

const SERIES: SeriesId = SeriesId(3);

fn image(blocks: &[&[(i64, f64)]]) -> Vec<u8> {
    common::image(&blocks.iter().map(|b| (SERIES.0, *b)).collect::<Vec<_>>())
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "blackbox-compaction-limit-{}-{}",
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
fn plans_uneven_rewrite_under_temporary_storage_budget() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let output = replacement();
    let budget = output.len() as u64;
    assert_ne!(
        fs::metadata(fixture.0.join("z.seg")).unwrap().len(),
        fs::metadata(fixture.0.join("a.seg")).unwrap().len()
    );
    let plan = match plan_compaction_output(&inventory, 0, budget, budget).unwrap() {
        OutputCompaction::Rewrite(plan) => plan,
        other => panic!("expected a rewrite plan, got {other:?}"),
    };
    engine
        .compact_file_with_output_limit(
            &pinned,
            &plan,
            &fixture.0.join("output.seg"),
            output.clone(),
            budget,
        )
        .unwrap();
    assert_eq!(replay(&engine.snapshot().unwrap()), replay(&pinned));
    assert_eq!(fs::read(fixture.0.join("output.seg")).unwrap(), output);
}

#[test]
fn defers_when_no_safe_group_fits_and_retains_originals() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let original_z = fs::read(fixture.0.join("z.seg")).unwrap();
    let original_a = fs::read(fixture.0.join("a.seg")).unwrap();
    let output = replacement();
    let budget = (output.len() as u64).saturating_sub(1);
    assert_eq!(
        plan_compaction_output(&inventory, 0, output.len() as u64, budget).unwrap(),
        OutputCompaction::Deferred(CompactionDeferral::OutputBudget)
    );
    let fallback = blackbox_engine::compaction::plan_compaction(&inventory, 0, u64::MAX)
        .unwrap()
        .unwrap();
    assert!(matches!(
        engine.compact_file_with_output_limit(
            &pinned,
            &fallback,
            &fixture.0.join("output.seg"),
            output,
            budget,
        ),
        Err(PublishCompactionError::OutputBudget)
    ));
    assert_eq!(fs::read(fixture.0.join("z.seg")).unwrap(), original_z);
    assert_eq!(fs::read(fixture.0.join("a.seg")).unwrap(), original_a);
    assert_eq!(engine.snapshot().unwrap().levels().unwrap(), inventory);
    assert_eq!(replay(&engine.snapshot().unwrap()), replay(&pinned));
    assert!(!fixture.0.join("output.seg").exists());
}
