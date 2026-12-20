use blackbox_engine::{compaction::plan_compaction, engine::Engine};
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
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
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
            "blackbox-write-amp-bench-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn seal(&self, engine: &Engine, name: &str, level: u32, samples: &[(i64, f64)]) {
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
        for &(t_ns, value) in samples {
            engine
                .append(&mut wal, SERIES, Sample { t_ns, value })
                .unwrap();
        }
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

fn read_series(path: &std::path::Path) -> Vec<(i64, f64)> {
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
    let merged: Vec<_> = inventory
        .iter()
        .flat_map(|segment| read_series(segment.sealed.path))
        .collect();
    let path = fixture.0.join(dest);
    engine
        .compact_file(&pinned, &plan, &path, image(&[&merged]))
        .unwrap();
    fs::metadata(path).unwrap().len()
}

fn report_header() {
    let target = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    let build_flags = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    println!("target: {target}");
    println!("build_flags: {build_flags}");
}

#[test]
fn reports_target_and_build_flags() {
    let _ = encode_entry(&[(1, 1.0)], 32);
    assert!(image(&[&[(1, 1.0)]]).starts_with(b"BSEG"));
    assert!(Fixture::new().0.is_dir());
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    fixture.seal(&engine, "a.seg", 0, FLUSH_A);
    fixture.seal(&engine, "b.seg", 1, FLUSH_B);
    assert!(compact(&fixture, &engine, "out.seg") > 0);
    report_header();
}

#[test]
fn measures_rewrite_amplification() {
    let setup_started = Instant::now();
    let fixture = Fixture::new();
    let engine = Engine::new(Default::default());
    let setup = setup_started.elapsed();
    let measure_started = Instant::now();
    fixture.seal(&engine, "a.seg", 0, FLUSH_A);
    fixture.seal(&engine, "b.seg", 1, FLUSH_B);
    let mut rewritten = compact(&fixture, &engine, "out1.seg");
    fixture.seal(&engine, "c.seg", 0, FLUSH_C);
    rewritten += compact(&fixture, &engine, "out2.seg");
    fixture.seal(&engine, "d.seg", 0, FLUSH_D);
    rewritten += compact(&fixture, &engine, "out3.seg");
    let measure = measure_started.elapsed();
    let samples = FLUSH_A.len() + FLUSH_B.len() + FLUSH_C.len() + FLUSH_D.len();
    let payload = samples as u64 * PAYLOAD_BYTES;
    report_header();
    println!("workload_samples: {samples}");
    println!("sample_distribution: series=1 timestamps=1..=8 flushes=4");
    println!("setup_ns: {}", setup.as_nanos());
    println!("measure_ns: {}", measure.as_nanos());
    println!("original_payload_bytes: {payload}");
    println!("rewritten_segment_bytes: {rewritten}");
    assert_eq!(payload, 176);
    assert_ne!(rewritten, payload);
}
