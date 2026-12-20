use blackbox_engine::{
    compaction::{plan_compaction, PublishCompactionError},
    engine::Engine,
    seal::{Destination, FileSeal, SealStorage},
};
use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
    footer::SegmentView,
};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, Sender},
    },
    time::Duration,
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
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "blackbox-revalidate-{}-{}",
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

const FIRST: &[(i64, f64)] = &[(2, 1.0), (2, -0.0), (2, 3.0)];
const SECOND: &[(i64, f64)] = &[(2, 4.0)];

fn replacement() -> Vec<u8> {
    image(&[&[FIRST, SECOND].concat()])
}

struct PauseSync {
    inner: FileSeal,
    visible: Sender<()>,
    proceed: Receiver<()>,
}

impl SealStorage for PauseSync {
    fn destination_path(&self) -> Option<&Path> {
        self.inner.destination_path()
    }

    fn destination(&mut self, expected: &[u8]) -> io::Result<Destination> {
        self.inner.destination(expected)
    }

    fn temporary(&mut self) -> io::Result<&mut dyn io::Write> {
        self.inner.temporary()
    }

    fn sync_file(&mut self) -> io::Result<()> {
        self.inner.sync_file()
    }

    fn rename(&mut self) -> io::Result<()> {
        self.inner.rename()
    }

    fn sync_directory(&mut self) -> io::Result<()> {
        self.visible.send(()).unwrap();
        self.proceed.recv_timeout(Duration::from_secs(10)).unwrap();
        self.inner.sync_directory()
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
fn encodes_revalidate_fixture_blocks() {
    let bytes = image(&[&[(2, 1.0), (2, 3.0)]]);
    assert!(SegmentView::open(&bytes).is_ok());
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    fixture.seal(&engine, "one.seg", 0, &[(2, 1.0)]);
    assert!(fixture.0.join("one.seg").is_file());
    let overlapping = Fixture::new();
    let engine = overlapping.overlapping();
    assert_eq!(replay(&engine.snapshot().unwrap()).len(), 4);
    assert_eq!(replacement(), image(&[&[FIRST, SECOND].concat()]));
}

#[test]
fn pause_storage_keeps_the_compaction_destination() {
    use std::sync::mpsc::channel;

    let fixture = Fixture::new();
    let destination = fixture.0.join("paused.seg");
    let (visible, _) = channel();
    let (_, proceed) = channel();
    let storage = PauseSync {
        inner: FileSeal::new(destination.clone()),
        visible,
        proceed,
    };
    assert_eq!(storage.destination_path(), Some(destination.as_path()));
}

fn compact_while_generation_changes(
    fixture: &Fixture,
    engine: &Engine,
    destination: PathBuf,
) -> Result<(), PublishCompactionError> {
    use std::{sync::mpsc::channel, thread};

    let pinned = engine.snapshot().unwrap();
    thread::scope(|scope| {
        let (visible, published) = channel();
        let (resume, proceed) = channel();
        let worker = scope.spawn(|| {
            let inventory = pinned.levels().unwrap();
            let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
            let mut storage = PauseSync {
                inner: FileSeal::new(destination.clone()),
                visible,
                proceed,
            };
            engine.compact_with(&pinned, &plan, &mut storage, replacement())
        });
        published.recv_timeout(Duration::from_secs(10)).unwrap();
        fixture.seal(engine, "new.seg", 2, &[(3, 5.0)]);
        resume.send(()).unwrap();
        worker.join().unwrap()
    })
}

fn compact_while_appending(
    fixture: &Fixture,
    engine: &Engine,
    destination: PathBuf,
) -> Result<(), PublishCompactionError> {
    use std::{sync::mpsc::channel, thread};

    let pinned = engine.snapshot().unwrap();
    thread::scope(|scope| {
        let (visible, published) = channel();
        let (resume, proceed) = channel();
        let worker = scope.spawn(|| {
            let inventory = pinned.levels().unwrap();
            let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
            let mut storage = PauseSync {
                inner: FileSeal::new(destination.clone()),
                visible,
                proceed,
            };
            engine.compact_with(&pinned, &plan, &mut storage, replacement())
        });
        published.recv_timeout(Duration::from_secs(10)).unwrap();
        fixture.append(engine, &[(3, 5.0)]);
        resume.send(()).unwrap();
        worker.join().unwrap()
    })
}

#[test]
fn rejects_a_generation_change_before_output_completion() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    let destination = fixture.0.join("stale.seg");
    assert!(matches!(
        compact_while_generation_changes(&fixture, &engine, destination),
        Err(PublishCompactionError::StaleSnapshot)
    ));
}

#[test]
fn keeps_the_newer_manifest_and_removes_unpublished_output() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    let original_z = fs::read(fixture.0.join("z.seg")).unwrap();
    let original_a = fs::read(fixture.0.join("a.seg")).unwrap();
    let destination = fixture.0.join("stale.seg");
    assert!(matches!(
        compact_while_generation_changes(&fixture, &engine, destination.clone()),
        Err(PublishCompactionError::StaleSnapshot)
    ));
    let newer = fs::read(fixture.0.join("new.seg")).unwrap();
    assert_eq!(fs::read(fixture.0.join("z.seg")).unwrap(), original_z);
    assert_eq!(fs::read(fixture.0.join("a.seg")).unwrap(), original_a);
    assert_eq!(newer, image(&[&[(3, 5.0)]]));
    assert!(!destination.exists());
    assert!(!destination.with_extension("seg.tmp").exists());
    let live = engine.snapshot().unwrap();
    let names: Vec<_> = live
        .levels()
        .unwrap()
        .into_iter()
        .map(|segment| segment.sealed.path.file_name().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["z.seg", "a.seg", "new.seg"]);
    assert_eq!(replay(&live).last().copied(), Some((3, 5.0f64.to_bits())));
}

#[test]
fn keeps_an_append_visible_after_compaction_output() {
    let fixture = Fixture::new();
    let engine = fixture.overlapping();
    let destination = fixture.0.join("compacted.seg");
    let _ = compact_while_appending(&fixture, &engine, destination);
    let live = engine.snapshot().unwrap();
    assert!(replay(&live)
        .iter()
        .any(|&(t_ns, bits)| t_ns == 3 && bits == 5.0f64.to_bits()));
}
