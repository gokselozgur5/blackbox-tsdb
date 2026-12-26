//! Restart cost as the unsealed tail grows over one fixed sealed image.
//!
//! Keep this the only test of the binary, so that no other test moves the peak.

use blackbox_engine::{engine::Engine, head::Head};
use blackbox_segment::{blocks, directory::DirectoryEntry};
use blackbox_wal::{crc32c, AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    io,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    time::Instant,
};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// The system allocator, counting the live bytes and their highest value.
struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), SeqCst) + layout.size();
        PEAK.fetch_max(live, SeqCst);
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), SeqCst);
        System.dealloc(pointer, layout);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const SEALED: i64 = 10_000;
const RUNS: usize = 9;

/// Input sample `n` of series 1: the first `SEALED` are sealed, the rest are the tail.
fn sample(n: i64) -> Sample {
    let (t_ns, value) = (n * 100_000, n as f64);
    Sample { t_ns, value }
}

fn sealed_image() -> Vec<u8> {
    let series_id = blocks::SeriesId(1);
    let segment = |Sample { t_ns, value }| blocks::Sample { t_ns, value };
    let samples: Vec<_> = (0..SEALED).map(sample).map(segment).collect();
    let (min_t_ns, max_t_ns) = (sample(0).t_ns, sample(SEALED - 1).t_ns);
    let block = blocks::encode_block(series_id, &samples).unwrap();
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([min_t_ns.to_le_bytes(), max_t_ns.to_le_bytes()].concat());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let entry = DirectoryEntry {
        series_id,
        sample_count: SEALED as u32,
        min_t_ns,
        max_t_ns,
        offset: bytes.len() as u32,
        len: block.len() as u32,
    };
    bytes.extend(block);
    let start = bytes.len() as u64;
    bytes.extend(entry.to_bytes());
    bytes.extend(start.to_le_bytes());
    bytes.extend(crc32c(&entry.to_bytes()).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

fn digest(samples: impl IntoIterator<Item = Sample>) -> u32 {
    let row = |s: Sample| [s.t_ns.to_le_bytes(), s.value.to_bits().to_le_bytes()].concat();
    crc32c(&samples.into_iter().flat_map(row).collect::<Vec<_>>())
}

/// An in-memory log that counts the bytes handed to recovery.
struct Log(Vec<u8>, usize);

impl RepairIo for Log {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        self.1 += self.0.len();
        Ok(self.0.clone())
    }

    fn truncate(&mut self, _: u64) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl AppendIo for Log {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend(bytes);
        Ok(bytes.len())
    }
}

fn log_with_tail(tail: i64) -> Log {
    let (flags, created_ns) = (0, 0);
    let mut log = Log(WalHeader { flags, created_ns }.encode().to_vec(), 0);
    let records: Vec<_> = (SEALED..SEALED + tail)
        .map(|n| (SeriesId(1), sample(n)))
        .collect();
    let mut wal = WalAppender::open(&mut log).unwrap();
    wal.append_batch(&records).unwrap();
    log.1 = 0;
    log
}

/// Recover once, timing and measuring only the recovery call.
/// The peak is counted from the bytes that were live before that call.
fn restart(image: &[u8], tail: i64) -> (usize, f64, usize) {
    let mut log = log_with_tail(tail);
    let original = log.0.clone();
    let sealed = vec![(PathBuf::from("sealed.bseg"), image.to_vec())];
    let head = Head::new(1, 2000);
    let before = LIVE.load(SeqCst);
    PEAK.store(before, SeqCst);
    let started = Instant::now();
    let engine = Engine::recover(head, sealed, &mut log).unwrap();
    let micros = started.elapsed().as_secs_f64() * 1e6;
    let peak = PEAK.load(SeqCst) - before;
    let snapshot = engine.snapshot().unwrap();
    let found = snapshot.scan(SeriesId(1), i64::MIN, i64::MAX).unwrap();
    assert_eq!(digest(found), digest((0..SEALED + tail).map(sample)));
    assert_eq!(log.1, original.len(), "tail of {tail}");
    assert_eq!(log.0, original, "recovery changed the log");
    (log.1, micros, peak)
}

#[test]
fn restart_replays_the_whole_log_and_recovers_every_input() {
    let setup = Instant::now();
    let image = sealed_image();
    let image_ms = setup.elapsed().as_secs_f64() * 1e3;
    let (arch, os) = (std::env::consts::ARCH, std::env::consts::OS);
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    println!("target {arch}-{os}, profile {profile}, {RUNS} runs per tail");
    println!(
        "sealed {SEALED} samples, {} bytes, setup {image_ms:.3} ms",
        image.len()
    );
    let replayed = [0, 1000, 2000].map(|tail| {
        let setup = Instant::now();
        drop(log_with_tail(tail));
        let log_ms = setup.elapsed().as_secs_f64() * 1e3;
        let mut runs: Vec<_> = (0..RUNS).map(|_| restart(&image, tail)).collect();
        runs.sort_by(|a, b| a.1.total_cmp(&b.1));
        let (bytes, min, median, max) = (runs[0].0, runs[0].1, runs[RUNS / 2].1, runs[RUNS - 1].1);
        let peak = runs.iter().map(|run| run.2).max().unwrap();
        println!("tail {tail} records, replayed {bytes} bytes, log setup {log_ms:.3} ms");
        println!("  recovery us min {min:.1} median {median:.1} max {max:.1}, peak {peak} bytes above the supplied image and log");
        bytes
    });
    assert_eq!(replayed[1] - replayed[0], replayed[2] - replayed[1]);
    assert!(replayed[1] > replayed[0]);
}
