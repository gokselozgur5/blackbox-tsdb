mod common;

use blackbox_engine::{
    compaction::{plan_compaction, PublishCompactionError},
    engine::Engine,
    replaces::{list_path, read, Replaced},
    seal::{Destination, FileSeal, SealError, SealStorage},
};
use blackbox_segment::{blocks::SeriesId as BlockSeries, views::IndexedSegmentView};
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const SERIES: SeriesId = SeriesId(3);

fn image(blocks: &[&[(i64, f64)]]) -> Vec<u8> {
    common::image(&blocks.iter().map(|&b| (SERIES.0, b)).collect::<Vec<_>>())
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
        for &(t_ns, value) in values {
            self.append_series(engine, SERIES, Sample { t_ns, value });
        }
    }

    fn append_series(&self, engine: &Engine, series: SeriesId, sample: Sample) {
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
        engine.append(&mut wal, series, sample).unwrap();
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

#[test]
fn a_list_without_its_output_replaces_nothing() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let output = fixture.0.join("c.seg");
    let mut storage = InterruptRename(FileSeal::new(output.clone()));
    assert!(engine
        .compact_with(&pinned, &plan, &mut storage, replacement())
        .is_err());
    assert!(list_path(&output).exists());
    assert!(!output.exists());
    assert_eq!(replay(&engine.snapshot().unwrap()), replay(&pinned));
    // Another image under the output's name is not the output of that list.
    assert_eq!(read(&output, &image(&[SECOND])).unwrap(), []);
    let listed = read(&output, &replacement()).unwrap();
    let z = Replaced::new(&fixture.0.join("z.seg"), &image(&[FIRST]));
    assert!(listed.contains(&z) && listed.len() == 2);
}

#[test]
fn a_later_output_lists_earlier_inputs_and_the_list_goes_with_its_output() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    let oldest = engine.snapshot().unwrap();
    let inventory = oldest.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let first = fixture.0.join("c.seg");
    engine
        .compact_file(&oldest, &plan, &first, replacement())
        .unwrap();
    // A level two segment gives the output of level one a group to join.
    fixture.seal(&engine, "e.seg", 2, &[(2, 8.0)]);
    let older = engine.snapshot().unwrap();
    let inventory = older.levels().unwrap();
    let plan = plan_compaction(&inventory, 1, u64::MAX).unwrap().unwrap();
    let second = fixture.0.join("d.seg");
    let all = image(&[&[FIRST, SECOND, &[(2, 8.0)]].concat()]);
    engine
        .compact_file(&older, &plan, &second, all.clone())
        .unwrap();
    // c.seg and e.seg, and z.seg and a.seg from the list of c.seg.
    assert_eq!(read(&second, &all).unwrap().len(), 4);

    // Only c.seg is released; the first snapshot still pins z.seg and a.seg.
    drop(older);
    let failed = engine.retry_retired_with(|_| Err(io::Error::other("kept")));
    assert!(failed.is_err() && list_path(&first).exists());
    engine.retry_retired().unwrap();
    assert!(!first.exists() && !list_path(&first).exists());
    assert!(fixture.0.join("z.seg").exists() && list_path(&second).exists());
    drop(oldest);
}

#[test]
fn a_reused_output_name_does_not_list_itself() {
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    let kept: &[(i64, f64)] = &[(5, 1.0)];
    let gone: &[(i64, f64)] = &[(1, 2.0), (9, 3.0)];
    fixture.seal(&engine, "h.seg", 3, kept);
    // One series per input: a series takes its timestamps only in order.
    let other = |series| common::image(&[(series, gone)]);
    for (series, level) in [(4, 2), (5, 4), (6, 5)] {
        for &(t_ns, value) in gone {
            let sample = Sample { t_ns, value };
            fixture.append_series(&engine, SeriesId(series), sample);
        }
        let path = fixture.0.join(format!("x{series}.seg"));
        engine
            .seal_file_at_level(&path, other(series), level)
            .unwrap();
    }
    engine.delete_range(1, 1).unwrap();
    engine.delete_range(9, 9).unwrap();

    let same = image(&[kept]);
    for (source, name) in [(2, "c.seg"), (3, "d.seg"), (4, "c.seg")] {
        let snapshot = engine.snapshot().unwrap();
        let inventory = snapshot.levels().unwrap();
        let plan = plan_compaction(&inventory, source, u64::MAX);
        let output = fixture.0.join(name);
        engine
            .compact_file(&snapshot, &plan.unwrap().unwrap(), &output, same.clone())
            .unwrap();
        drop(snapshot);
        engine.retry_retired().unwrap();
    }

    let output = fixture.0.join("c.seg");
    let listed = read(&output, &same).unwrap();
    assert!(!listed.contains(&Replaced::new(&output, &same)));
    let listed_as = |name: &str, image: &[u8]| Replaced::new(&fixture.0.join(name), image);
    for series in [4, 5, 6] {
        let name = format!("x{series}.seg");
        assert!(listed.contains(&listed_as(&name, &other(series))), "{name}");
    }
    assert!(listed.contains(&listed_as("h.seg", &same)));
    assert!(listed.contains(&listed_as("d.seg", &same)));
}
