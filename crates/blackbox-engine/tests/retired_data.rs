use blackbox_engine::{compaction::plan_compaction, engine::Engine, snapshot::Snapshot};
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

fn encode_entry(series: u32, block: &[(i64, f64)], offset: u32) -> (DirectoryEntry, Vec<u8>) {
    let series_id = BlockSeries(series);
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

fn image(blocks: &[(u32, &[(i64, f64)])]) -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    let times = || {
        blocks
            .iter()
            .flat_map(|(_, block)| block.iter().map(|pair| pair.0))
    };
    bytes.extend(times().min().unwrap().to_le_bytes());
    bytes.extend(times().max().unwrap().to_le_bytes());
    bytes.extend((blocks.len() as u32).to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let mut index = Vec::new();
    for &(series, block) in blocks {
        let (entry, encoded) = encode_entry(series, block, bytes.len() as u32);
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

const LEFT: SeriesId = SeriesId(3);
const RIGHT: SeriesId = SeriesId(5);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "blackbox-retired-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    fn append(&self, engine: &Engine, series: SeriesId, values: &[(i64, f64)]) {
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
                .append(&mut wal, series, Sample { t_ns, value })
                .unwrap();
        }
    }

    fn seal(
        &self,
        engine: &Engine,
        name: &str,
        level: u32,
        left: &[(i64, f64)],
        right: &[(i64, f64)],
    ) {
        self.append(engine, LEFT, left);
        self.append(engine, RIGHT, right);
        engine
            .seal_file_at_level(
                &self.0.join(name),
                image(&[(LEFT.0, left), (RIGHT.0, right)]),
                level,
            )
            .unwrap();
    }
}

fn read_series(path: &Path, series: SeriesId) -> Vec<(i64, u64)> {
    let bytes = fs::read(path).unwrap();
    IndexedSegmentView::open(&bytes)
        .unwrap()
        .scan_series(BlockSeries(series.0), i64::MIN, i64::MAX)
        .unwrap()
        .map(|sample| {
            let sample = sample.unwrap();
            (sample.t_ns, sample.value.to_bits())
        })
        .collect()
}

#[derive(Clone)]
struct File {
    path: PathBuf,
    left: Vec<(i64, u64)>,
    right: Vec<(i64, u64)>,
}

#[derive(Clone, Default)]
struct Stream {
    files: Vec<File>,
    deletions: Vec<(i64, i64)>,
}

impl Stream {
    fn covers(&self, t_ns: i64) -> bool {
        self.deletions
            .iter()
            .any(|&(start, end)| start <= t_ns && t_ns <= end)
    }

    fn visible(&self, series: SeriesId) -> Vec<(i64, u64)> {
        self.files
            .iter()
            .flat_map(|file| {
                if series == LEFT {
                    file.left.iter().copied()
                } else {
                    file.right.iter().copied()
                }
            })
            .filter(|&(t_ns, _)| !self.covers(t_ns))
            .collect()
    }
}

struct Originals(Vec<(PathBuf, Vec<u8>)>);

impl Originals {
    fn retain(&mut self, path: &Path) {
        self.0.push((path.to_path_buf(), fs::read(path).unwrap()));
    }

    fn check(&self, op: &str) {
        for (path, bytes) in &self.0 {
            if path.exists() && fs::read(path).unwrap() != *bytes {
                fail(op, &format!("bytes changed at {}", path.display()));
            }
        }
    }
}

fn bits(samples: &[(i64, f64)]) -> Vec<(i64, u64)> {
    samples
        .iter()
        .map(|&(t_ns, value)| (t_ns, value.to_bits()))
        .collect()
}

fn floats(samples: &[(i64, u64)]) -> Vec<(i64, f64)> {
    samples
        .iter()
        .map(|&(t_ns, bits)| (t_ns, f64::from_bits(bits)))
        .collect()
}

fn seed(fixture: &Fixture, engine: &Engine, originals: &mut Originals) -> Stream {
    let layout = [
        (
            "deep.seg",
            2,
            &[(1, 1.0), (2, 2.0), (3, 3.0), (4, 4.0)][..],
            &[(1, 101.0), (2, 102.0), (4, 104.0)][..],
        ),
        (
            "mid.seg",
            1,
            &[(3, 30.0), (4, 40.0), (5, 5.0), (6, 6.0)][..],
            &[(4, 140.0), (6, 106.0)][..],
        ),
        (
            "top.seg",
            0,
            &[(5, 50.0), (6, 60.0), (7, 7.0), (8, 8.0)][..],
            &[(6, 160.0), (8, 108.0)][..],
        ),
    ];
    let mut stream = Stream::default();
    for (name, level, left, right) in layout {
        fixture.seal(engine, name, level, left, right);
        let path = fixture.0.join(name);
        originals.retain(&path);
        stream.files.push(File {
            path,
            left: bits(left),
            right: bits(right),
        });
    }
    stream
}

fn remove(engine: &Engine, stream: &mut Stream, start: i64, end: i64) {
    engine.delete_range(start, end).unwrap();
    stream.deletions.push((start, end));
}

fn selected_samples(stream: &Stream, selected: &[PathBuf], series: SeriesId) -> Vec<(i64, u64)> {
    stream
        .files
        .iter()
        .filter(|file| selected.contains(&file.path))
        .flat_map(|file| {
            if series == LEFT {
                file.left.iter().copied()
            } else {
                file.right.iter().copied()
            }
        })
        .filter(|&(t_ns, _)| !stream.covers(t_ns))
        .collect()
}

fn compact(fixture: &Fixture, engine: &Engine, stream: &mut Stream, source: u32, dest: &str) {
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, source, u64::MAX)
        .unwrap()
        .unwrap();
    let selected: Vec<_> = plan
        .inputs
        .iter()
        .map(|input| input.sealed.path.to_path_buf())
        .collect();
    let left = selected_samples(stream, &selected, LEFT);
    let right = selected_samples(stream, &selected, RIGHT);
    let left_f = floats(&left);
    let right_f = floats(&right);
    let path = fixture.0.join(dest);
    engine
        .compact_file(
            &pinned,
            &plan,
            &path,
            image(&[(LEFT.0, &left_f), (RIGHT.0, &right_f)]),
        )
        .unwrap();
    stream.files.retain(|file| !selected.contains(&file.path));
    stream.files.push(File { path, left, right });
    let next = engine.snapshot().unwrap();
    let live = next.levels().unwrap();
    stream.files.sort_by_key(|file| {
        live.iter()
            .position(|segment| segment.sealed.path == file.path)
            .unwrap()
    });
}

fn apply_ranges(engine: &Engine, stream: &mut Stream) {
    remove(engine, stream, 2, 3);
    remove(engine, stream, 2, 2);
    remove(engine, stream, 5, 5);
    remove(engine, stream, 6, 6);
}

fn replay(snapshot: &Snapshot, series: SeriesId) -> Vec<(i64, u64)> {
    snapshot
        .scan(series, i64::MIN, i64::MAX)
        .unwrap()
        .into_iter()
        .map(|sample| (sample.t_ns, sample.value.to_bits()))
        .collect()
}

fn check_scan(op: &str, engine: &Engine, stream: &Stream, series: SeriesId) {
    let got = replay(&engine.snapshot().unwrap(), series);
    let expected = stream.visible(series);
    if let Some(detail) = first_mismatch(&got, &expected) {
        fail(op, &detail);
    }
}

fn fail(op: &str, detail: &str) -> ! {
    panic!("smallest mismatching input ({op}): {detail}");
}

fn first_mismatch(got: &[(i64, u64)], expected: &[(i64, u64)]) -> Option<String> {
    let limit = got.len().min(expected.len());
    for index in 0..limit {
        if got[index] != expected[index] {
            return Some(format!(
                "index {index} got {:?} expected {:?}",
                got[index], expected[index]
            ));
        }
    }
    (got.len() != expected.len()).then(|| format!("len {} expected {}", got.len(), expected.len()))
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn encodes_fixture_blocks_with_inclusive_bounds() {
    let (entry, encoded) = encode_entry(3, &[(1, 1.0), (3, 4.0)], 32);
    assert_eq!(entry.min_t_ns, 1);
    assert_eq!(entry.max_t_ns, 3);
    assert_eq!(entry.offset, 32);
    assert_eq!(entry.len, encoded.len() as u32);
    assert_eq!(entry.series_id, BlockSeries(3));
    assert!(image(&[(3, &[(1, 1.0), (3, 4.0)])]).starts_with(b"BSEG"));
    assert!(Fixture::new().0.is_dir());
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    fixture.seal(&engine, "one.seg", 0, &[(1, 1.0)], &[(1, 101.0)]);
    assert_eq!(floats(&bits(&[(1, 1.0)])), [(1, 1.0)]);
    assert_eq!(
        read_series(&fixture.0.join("one.seg"), LEFT),
        [(1, 1.0f64.to_bits())]
    );
    assert_eq!(
        read_series(&fixture.0.join("one.seg"), RIGHT),
        [(1, 101.0f64.to_bits())]
    );
    let mut stream = Stream::default();
    stream.files.push(File {
        path: fixture.0.join("one.seg"),
        left: read_series(&fixture.0.join("one.seg"), LEFT),
        right: read_series(&fixture.0.join("one.seg"), RIGHT),
    });
    stream.deletions.push((1, 1));
    assert!(stream.visible(LEFT).is_empty());
    assert!(stream.visible(RIGHT).is_empty());
    if let Some(detail) = first_mismatch(&stream.visible(LEFT), &[]) {
        fail("filter", &detail);
    }
    let mut originals = Originals(Vec::new());
    originals.retain(&fixture.0.join("one.seg"));
    originals.check("retain");
    stream.deletions.clear();
    check_scan("scan", &engine, &stream, LEFT);
    check_scan("scan", &engine, &stream, RIGHT);
    let engine = Engine::new(Default::default());
    let fixture = Fixture::new();
    let mut originals = Originals(Vec::new());
    let stream = seed(&fixture, &engine, &mut originals);
    check_scan("seed", &engine, &stream, LEFT);
    check_scan("seed", &engine, &stream, RIGHT);
}

#[test]
fn applies_partial_contained_and_adjacent_deletion_ranges() {
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    let mut originals = Originals(Vec::new());
    let mut stream = seed(&fixture, &engine, &mut originals);
    apply_ranges(&engine, &mut stream);
    originals.check("delete");
    check_scan("delete", &engine, &stream, LEFT);
    check_scan("delete", &engine, &stream, RIGHT);
    let paths: Vec<_> = stream.files.iter().map(|file| file.path.clone()).collect();
    assert_eq!(
        selected_samples(&stream, &paths, LEFT),
        stream.visible(LEFT)
    );
    compact(&fixture, &engine, &mut stream, 0, "out0.seg");
    originals.check("compact-0");
    check_scan("compact-0", &engine, &stream, LEFT);
    compact(&fixture, &engine, &mut stream, 1, "out1.seg");
    originals.check("compact-1");
    check_scan("compact-1", &engine, &stream, LEFT);
    check_scan("compact-1", &engine, &stream, RIGHT);
    assert_eq!(
        stream.visible(LEFT),
        [
            (1, 1.0f64.to_bits()),
            (4, 4.0f64.to_bits()),
            (4, 40.0f64.to_bits()),
            (7, 7.0f64.to_bits()),
            (8, 8.0f64.to_bits())
        ]
    );
}

#[test]
fn preserves_the_other_series_exactly_after_two_compactions() {
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    let mut originals = Originals(Vec::new());
    let mut stream = seed(&fixture, &engine, &mut originals);
    let before = stream.visible(RIGHT);
    apply_ranges(&engine, &mut stream);
    compact(&fixture, &engine, &mut stream, 0, "out0.seg");
    compact(&fixture, &engine, &mut stream, 1, "out1.seg");
    originals.check("preserve");
    check_scan("preserve", &engine, &stream, RIGHT);
    let kept: Vec<_> = before
        .into_iter()
        .filter(|&(t_ns, _)| !stream.covers(t_ns))
        .collect();
    assert_eq!(replay(&engine.snapshot().unwrap(), RIGHT), kept);
    assert_eq!(
        kept,
        [
            (1, 101.0f64.to_bits()),
            (4, 104.0f64.to_bits()),
            (4, 140.0f64.to_bits()),
            (8, 108.0f64.to_bits())
        ]
    );
}
