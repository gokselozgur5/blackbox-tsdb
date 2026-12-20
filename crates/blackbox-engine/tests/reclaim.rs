use blackbox_engine::{compaction::plan_compaction, engine::Engine};
use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
    views::IndexedSegmentView,
};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const SERIES_ID: u32 = 3;
const SERIES: SeriesId = SeriesId(SERIES_ID);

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
            "blackbox-reclaim-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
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
}

fn read_file(path: &Path) -> Vec<(i64, u64)> {
    let bytes = fs::read(path).unwrap();
    IndexedSegmentView::open(&bytes)
        .unwrap()
        .scan_series(BlockSeries(SERIES_ID), i64::MIN, i64::MAX)
        .unwrap()
        .map(|sample| {
            let sample = sample.unwrap();
            (sample.t_ns, sample.value.to_bits())
        })
        .collect()
}

fn replay(snapshot: &blackbox_engine::snapshot::Snapshot) -> Vec<(i64, u64)> {
    snapshot
        .scan(SERIES, i64::MIN, i64::MAX)
        .unwrap()
        .into_iter()
        .map(|sample| (sample.t_ns, sample.value.to_bits()))
        .collect()
}

#[derive(Clone)]
struct File {
    path: PathBuf,
    samples: Vec<(i64, u64)>,
}

#[derive(Clone, Default)]
struct Store {
    files: Vec<File>,
    head: Vec<(i64, u64)>,
    deletions: Vec<(i64, i64)>,
}

impl Store {
    fn covers(&self, t_ns: i64) -> bool {
        self.deletions
            .iter()
            .any(|&(start, end)| start <= t_ns && t_ns <= end)
    }

    fn visible(&self) -> Vec<(i64, u64)> {
        self.files
            .iter()
            .flat_map(|file| file.samples.iter().copied())
            .chain(self.head.iter().copied())
            .filter(|&(t_ns, _)| !self.covers(t_ns))
            .collect()
    }

    fn overlaps(&self, start: i64, end: i64) -> bool {
        self.files
            .iter()
            .flat_map(|file| file.samples.iter())
            .chain(self.head.iter())
            .any(|&(t_ns, _)| start <= t_ns && t_ns <= end)
    }
}

fn fail(step: usize, op: &str, detail: &str) -> ! {
    panic!("first failing input at step {step} ({op}): {detail}");
}

fn check_scan(step: usize, op: &str, engine: &Engine, store: &Store) {
    let got = replay(&engine.snapshot().unwrap());
    let expected = store.visible();
    if got != expected {
        fail(step, op, &format!("scan {got:?} expected {expected:?}"));
    }
}

fn check_files(step: usize, op: &str, store: &Store) {
    for file in &store.files {
        let got = read_file(&file.path);
        if got != file.samples {
            fail(
                step,
                op,
                &format!(
                    "{} {got:?} expected {:?}",
                    file.path.display(),
                    file.samples
                ),
            );
        }
    }
}

fn insert(fixture: &Fixture, engine: &Engine, store: &mut Store, values: &[(i64, f64)]) {
    fixture.append(engine, values);
    store
        .head
        .extend(values.iter().map(|&(t_ns, value)| (t_ns, value.to_bits())));
}

fn seal(fixture: &Fixture, engine: &Engine, store: &mut Store, name: &str, level: u32) {
    let samples: Vec<_> = store
        .head
        .iter()
        .map(|&(t_ns, bits)| (t_ns, f64::from_bits(bits)))
        .collect();
    let path = fixture.0.join(name);
    engine
        .seal_file_at_level(&path, image(&[&samples]), level)
        .unwrap();
    store.files.push(File {
        path,
        samples: std::mem::take(&mut store.head),
    });
}

fn remove(engine: &Engine, store: &mut Store, start: i64, end: i64) {
    engine.delete_range(start, end).unwrap();
    store.deletions.push((start, end));
}

fn compact(fixture: &Fixture, engine: &Engine, store: &mut Store, dest: &str) -> bool {
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let Some(plan) =
        (0..8).find_map(|source| plan_compaction(&inventory, source, u64::MAX).unwrap())
    else {
        return false;
    };
    let selected: Vec<_> = plan
        .inputs
        .iter()
        .map(|input| input.sealed.path.to_path_buf())
        .collect();
    let merged: Vec<_> = store
        .files
        .iter()
        .filter(|file| selected.contains(&file.path))
        .flat_map(|file| file.samples.iter().copied())
        .filter(|&(t_ns, _)| !store.covers(t_ns))
        .collect();
    if merged.is_empty() || merged.windows(2).any(|pair| pair[0].0 > pair[1].0) {
        return false;
    }
    let samples: Vec<_> = merged
        .iter()
        .map(|&(t_ns, bits)| (t_ns, f64::from_bits(bits)))
        .collect();
    let path = fixture.0.join(dest);
    engine
        .compact_file(&pinned, &plan, &path, image(&[&samples]))
        .unwrap();
    store.files.retain(|file| !selected.contains(&file.path));
    store.files.push(File {
        path,
        samples: merged,
    });
    let snapshot = engine.snapshot().unwrap();
    let live = snapshot.levels().unwrap();
    store.files.sort_by_key(|file| {
        live.iter()
            .position(|segment| segment.sealed.path == file.path)
            .unwrap()
    });
    true
}

struct Pin {
    snapshot: blackbox_engine::snapshot::Snapshot,
    visible: Vec<(i64, u64)>,
    files: Vec<PathBuf>,
}

fn pin(engine: &Engine, store: &Store) -> Pin {
    Pin {
        snapshot: engine.snapshot().unwrap(),
        visible: store.visible(),
        files: store.files.iter().map(|file| file.path.clone()).collect(),
    }
}

fn segment_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".seg") || name.ends_with(".seg.tmp"))
        .collect();
    names.sort();
    names
}

fn check_disk(step: usize, op: &str, fixture: &Fixture, store: &Store, pinned: &[PathBuf]) {
    let mut expected: Vec<_> = store
        .files
        .iter()
        .map(|file| {
            file.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .chain(
            pinned
                .iter()
                .map(|path| path.file_name().unwrap().to_string_lossy().into_owned()),
        )
        .collect();
    expected.sort();
    expected.dedup();
    let got = segment_names(&fixture.0);
    if got != expected {
        fail(step, op, &format!("files {got:?} expected {expected:?}"));
    }
}

fn reclaim(engine: &Engine, store: &mut Store) {
    engine.retry_retired().unwrap();
    engine.reclaim_tombstones().unwrap();
    let kept: Vec<_> = store
        .deletions
        .iter()
        .copied()
        .filter(|&(start, end)| store.overlaps(start, end))
        .collect();
    store.deletions = kept;
}

fn check_tombstones(step: usize, op: &str, engine: &Engine, store: &Store) {
    let got: Vec<_> = engine
        .snapshot()
        .unwrap()
        .deletion_ranges()
        .into_iter()
        .map(|range| (range.start_ns, range.end_ns))
        .collect();
    if got != store.deletions {
        fail(
            step,
            op,
            &format!("tombstones {got:?} expected {:?}", store.deletions),
        );
    }
}

fn check_pin(step: usize, op: &str, held: &Pin) {
    let got = replay(&held.snapshot);
    if got != held.visible {
        fail(
            step,
            op,
            &format!("pinned scan {got:?} expected {:?}", held.visible),
        );
    }
}

#[test]
fn cycles_inserts_removals_compactions_and_snapshot_release() {
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    let mut store = Store::default();
    let mut step = 0;
    let mut tick = |op: &str, store: &Store, pin: Option<&Pin>| {
        step += 1;
        check_scan(step, op, &engine, store);
        check_files(step, op, store);
        if let Some(held) = pin {
            check_pin(step, op, held);
        }
    };

    insert(&fixture, &engine, &mut store, &[(1, 1.0), (2, 2.0)]);
    seal(&fixture, &engine, &mut store, "a.seg", 1);
    tick("seal-a", &store, None);
    insert(&fixture, &engine, &mut store, &[(2, 3.0), (3, 4.0)]);
    seal(&fixture, &engine, &mut store, "b.seg", 0);
    tick("seal-b", &store, None);
    let held = pin(&engine, &store);
    tick("pin", &store, Some(&held));
    remove(&engine, &mut store, 2, 2);
    tick("delete-2", &store, Some(&held));
    assert!(compact(&fixture, &engine, &mut store, "out0.seg"));
    tick("compact-0", &store, Some(&held));
    drop(held);
    engine.retry_retired().unwrap();
    tick("release", &store, None);
}

#[test]
fn reclaims_unreachable_files_and_obsolete_tombstones() {
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    let mut store = Store::default();
    insert(&fixture, &engine, &mut store, &[(1, 1.0), (2, 2.0)]);
    seal(&fixture, &engine, &mut store, "a.seg", 1);
    insert(&fixture, &engine, &mut store, &[(2, 3.0), (3, 4.0)]);
    seal(&fixture, &engine, &mut store, "b.seg", 0);
    let held = pin(&engine, &store);
    remove(&engine, &mut store, 2, 2);
    assert!(compact(&fixture, &engine, &mut store, "out0.seg"));
    check_disk(1, "pinned-compact", &fixture, &store, &held.files);
    check_tombstones(1, "pinned-compact", &engine, &store);
    drop(held);
    reclaim(&engine, &mut store);
    check_scan(2, "reclaim", &engine, &store);
    check_files(2, "reclaim", &store);
    check_disk(2, "reclaim", &fixture, &store, &[]);
    check_tombstones(2, "reclaim", &engine, &store);
    insert(&fixture, &engine, &mut store, &[(4, 5.0), (5, 6.0)]);
    seal(&fixture, &engine, &mut store, "c.seg", 1);
    insert(&fixture, &engine, &mut store, &[(5, 7.0), (6, 8.0)]);
    seal(&fixture, &engine, &mut store, "d.seg", 0);
    remove(&engine, &mut store, 5, 5);
    assert!(compact(&fixture, &engine, &mut store, "out1.seg"));
    reclaim(&engine, &mut store);
    check_scan(3, "second-cycle", &engine, &store);
    check_disk(3, "second-cycle", &fixture, &store, &[]);
    check_tombstones(3, "second-cycle", &engine, &store);
    assert_eq!(
        store.visible(),
        [
            (1, 1.0f64.to_bits()),
            (3, 4.0f64.to_bits()),
            (4, 5.0f64.to_bits()),
            (6, 8.0f64.to_bits())
        ]
    );
}
