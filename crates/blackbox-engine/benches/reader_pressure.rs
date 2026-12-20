use blackbox_engine::{engine::Engine, head::Head};
use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    fs,
    mem::size_of,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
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
            "blackbox-reader-pressure-bench-{}-{}",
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

fn cycle_samples(cycle: i64) -> [(i64, f64); 3] {
    let base = cycle * 3;
    [(base + 1, 1.0), (base + 2, 2.0), (base + 3, 3.0)]
}

#[test]
fn reports_target_and_build_flags() {
    let (entry, encoded) = encode_entry(&[(1, 1.0)], 32);
    assert_eq!(entry.offset, 32);
    assert_eq!(entry.len, encoded.len() as u32);
    assert!(image(&[&[(1, 1.0)]]).starts_with(b"BSEG"));
    assert!(Fixture::new().0.is_dir());
    let fixture = Fixture::new();
    let engine = Engine::new(Head::new(1, SAMPLES_PER_SERIES));
    fixture.append(&engine, &[(1, 1.0), (2, 2.0), (3, 3.0)]);
    fixture.seal(&engine, "one.seg", &[(1, 1.0), (2, 2.0), (3, 3.0)]);
    assert!(fixture.0.join("one.seg").is_file());
    report_header();
}

#[test]
fn measures_reader_pressure_under_snapshot_turnover() {
    let setup_started = Instant::now();
    let observer = Head::with_buffer_limit(1, SAMPLES_PER_SERIES, BUFFER_LIMIT);
    let engine = Engine::new(observer.clone());
    let fixture = Fixture::new();
    let setup = setup_started.elapsed();
    let measure_started = Instant::now();
    let mut active = 0;
    let mut pinned = 0;
    let mut reserved_live = 0;
    let mut released = Vec::new();
    let mut sealed_file_bytes = Vec::new();
    let mut cumulative_sealed = 0;
    for cycle in 0..CYCLES {
        let samples = cycle_samples(cycle);
        fixture.append(&engine, &samples[..2]);
        active = observer.reserved_buffer_bytes();
        let older = engine.snapshot().unwrap();
        fixture.append(&engine, &samples[2..]);
        let newer = engine.snapshot().unwrap();
        reserved_live = observer.reserved_buffer_bytes();
        pinned = reserved_live - active;
        drop(older);
        fixture.seal(&engine, &format!("gen{cycle}.seg"), &samples);
        let sealed_len = fs::metadata(fixture.0.join(format!("gen{cycle}.seg")))
            .unwrap()
            .len();
        assert_eq!(sealed_len, SEALED_FILE_BYTES);
        cumulative_sealed += sealed_len;
        sealed_file_bytes.push(cumulative_sealed);
        drop(newer);
        released.push(observer.reserved_buffer_bytes());
    }
    let held_fixture = Fixture::new();
    let held_observer = Head::with_buffer_limit(1, SAMPLES_PER_SERIES, BUFFER_LIMIT);
    let held_engine = Engine::new(held_observer.clone());
    let first = cycle_samples(0);
    held_fixture.append(&held_engine, &first);
    held_fixture.seal(&held_engine, "gen0.seg", &first);
    let held = held_engine.snapshot().unwrap();
    assert_eq!(held.scan(SERIES, 1, 12).unwrap().len(), 3);
    assert_eq!(held_observer.reserved_buffer_bytes(), 0);
    let second = cycle_samples(1);
    held_fixture.append(&held_engine, &second);
    held_fixture.seal(&held_engine, "gen1.seg", &second);
    let held_scan_after_next_seal = held.scan(SERIES, 1, 12).unwrap().len();
    assert_eq!(held_scan_after_next_seal, 3);
    assert_eq!(held_observer.reserved_buffer_bytes(), 0);
    assert_eq!(
        held_engine
            .snapshot()
            .unwrap()
            .scan(SERIES, 1, 12)
            .unwrap()
            .len(),
        6
    );
    drop(held);
    assert_eq!(held_observer.reserved_buffer_bytes(), 0);
    let measure = measure_started.elapsed();
    report_header();
    println!("workload_samples: {}", CYCLES * 3);
    println!("sample_distribution: series=1 timestamps=1..=12 cycles=4");
    println!("setup_ns: {}", setup.as_nanos());
    println!("measure_ns: {}", measure.as_nanos());
    println!("active_bytes: {active}");
    println!("pinned_bytes: {pinned}");
    println!("reserved_live_bytes: {reserved_live}");
    println!("released_reserved_bytes: {:?}", released);
    println!("sealed_file_bytes: {:?}", sealed_file_bytes);
    println!("held_scan_after_next_seal: {held_scan_after_next_seal}");
    assert_eq!(active, GENERATION_BYTES);
    assert_eq!(reserved_live, 2 * GENERATION_BYTES);
    assert_eq!(pinned, GENERATION_BYTES);
    assert_eq!(released, vec![0; CYCLES as usize]);
    assert_eq!(sealed_file_bytes, vec![123, 246, 369, 492]);
}
