use blackbox_cli::{
    encode_frame, IngestConfig, IngestGate, IngestSample, IngestServer, IngestStore,
};
use blackbox_wal::{Sample, SeriesId};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

fn fixture() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "blackbox-speed-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    dir
}

#[test]
fn speed_fixture_creates_an_isolated_directory() {
    let dir = fixture();
    assert!(dir.is_dir());
    fs::remove_dir_all(dir).unwrap();
}

fn records(series: u32, start: i64, count: i64) -> Vec<IngestSample> {
    let mut out = Vec::new();
    for t_ns in start..start + count {
        for id in 0..series {
            out.push(IngestSample {
                series: SeriesId(id),
                sample: Sample {
                    t_ns,
                    value: t_ns as f64,
                },
            });
        }
    }
    out
}

#[test]
fn speed_records_cover_each_series_and_timestamp() {
    let built = records(2, 4, 3);
    assert_eq!(built.len(), 6);
    assert_eq!(built[0].series, SeriesId(0));
    assert_eq!(built[0].sample.t_ns, 4);
    assert_eq!(built[5].series, SeriesId(1));
    assert_eq!(built[5].sample.t_ns, 6);
}

fn report_header() {
    let compiler = std::process::Command::new(option_env!("RUSTC").unwrap_or("rustc"))
        .arg("--version")
        .output()
        .expect("rustc --version");
    assert!(compiler.status.success(), "rustc --version failed");
    println!(
        "compiler={}",
        std::str::from_utf8(&compiler.stdout).unwrap().trim()
    );
    println!("target={}-{}", std::env::consts::ARCH, std::env::consts::OS);
}

#[test]
fn speed_report_includes_compiler_and_target() {
    report_header();
}

const SERIES: u32 = 128;
const WARMUP_PER_SERIES: i64 = 256;
const MEASURE_PER_SERIES: i64 = 1536;
const MIN_SAMPLES_PER_SEC: f64 = 1_000_000.0;
const QUEUE_DEPTH: usize = 8;
const SYNC_POLICY: &str = "barrier-before-ack";

fn write_records(stream: &mut TcpStream, batch: &[IngestSample]) {
    let mut buf = Vec::with_capacity(batch.len().saturating_mul(24));
    for record in batch {
        buf.extend_from_slice(&encode_frame(record.series, record.sample));
    }
    stream.write_all(&buf).unwrap();
}

fn read_acks(stream: &mut TcpStream, count: usize) {
    let mut ack = vec![0; count.saturating_mul(8)];
    stream.read_exact(&mut ack).unwrap();
}

#[test]
fn sustained_buffered_ingest_meets_reference_throughput() {
    let dir = fixture();
    let server = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: QUEUE_DEPTH,
            gate: IngestGate::open(),
        },
    )
    .unwrap();
    let mut writer = TcpStream::connect(server.addr()).unwrap();
    writer.set_nodelay(true).unwrap();
    let mut reader = writer.try_clone().unwrap();
    let warmup = records(SERIES, 0, WARMUP_PER_SERIES);
    let measured = records(SERIES, WARMUP_PER_SERIES, MEASURE_PER_SERIES);
    write_records(&mut writer, &warmup);
    read_acks(&mut reader, warmup.len());
    let started = Instant::now();
    let samples = measured.len() as u64;
    let writer_thread = thread::spawn(move || {
        write_records(&mut writer, &measured);
    });
    read_acks(&mut reader, samples as usize);
    writer_thread.join().unwrap();
    let elapsed = started.elapsed();
    let rate = samples as f64 / elapsed.as_secs_f64();
    report_header();
    println!("workload=single-thread unpaused TCP ingest with barrier-before-ack");
    println!(
        "series={SERIES} warmup={WARMUP_PER_SERIES} samples={samples} queue_depth={QUEUE_DEPTH}"
    );
    println!("sync_policy={SYNC_POLICY}");
    println!("elapsed_ns={} rate={rate:.0}", elapsed.as_nanos());
    assert_eq!(
        server.accepted().len() as u64,
        warmup.len() as u64 + samples
    );
    if !cfg!(debug_assertions) {
        assert!(
            rate >= MIN_SAMPLES_PER_SEC,
            "buffered ingest {rate:.0} samples/sec is below {MIN_SAMPLES_PER_SEC:.0}"
        );
    }
    drop(reader);
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

fn start_ingest(dir: &std::path::Path) -> IngestServer {
    IngestServer::start(
        dir,
        IngestConfig {
            buffer_frames: QUEUE_DEPTH,
            gate: IngestGate::open(),
        },
    )
    .unwrap()
}

#[test]
fn dropping_server_after_paused_clients_disconnect_returns() {
    let dir = fixture();
    let gate = IngestGate::paused();
    let server = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: QUEUE_DEPTH,
            gate: gate.clone(),
        },
    )
    .unwrap();
    let mut first = TcpStream::connect(server.addr()).unwrap();
    let first_record = records(1, 1, 1).remove(0);
    first
        .write_all(&encode_frame(first_record.series, first_record.sample))
        .unwrap();
    server.wait_for_queued(1);
    thread::sleep(Duration::from_millis(50));
    let mut second = TcpStream::connect(server.addr()).unwrap();
    let second_record = records(1, 2, 1).remove(0);
    second
        .write_all(&encode_frame(second_record.series, second_record.sample))
        .unwrap();
    let started = Instant::now();
    while server.queued_frames() < 2 {
        assert!(started.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(5));
    }
    drop(first);
    gate.resume();
    drop(second);
    let (done, finished) = std::sync::mpsc::channel();
    thread::spawn(move || {
        drop(server);
        let _ = done.send(());
    });
    finished
        .recv_timeout(Duration::from_secs(2))
        .expect("server drop hung after paused clients disconnected");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ingest_reports_configured_queue_depth_and_sync_policy() {
    let dir = fixture();
    let gate = IngestGate::paused();
    let server = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: QUEUE_DEPTH,
            gate: gate.clone(),
        },
    )
    .unwrap();
    let mut client = TcpStream::connect(server.addr()).unwrap();
    let writer = thread::spawn(move || {
        for record in records(1, 0, QUEUE_DEPTH as i64 + 4) {
            client
                .write_all(&encode_frame(record.series, record.sample))
                .unwrap();
        }
    });
    let started = Instant::now();
    while server.queued_frames() < QUEUE_DEPTH {
        assert!(started.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(5));
    }
    let observed = server.queued_frames();
    report_header();
    println!("queue_depth={QUEUE_DEPTH} observed_queue={observed}");
    println!("sync_policy={SYNC_POLICY}");
    assert!(observed <= QUEUE_DEPTH);
    assert_eq!(observed, QUEUE_DEPTH);
    gate.resume();
    writer.join().unwrap();
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reopen_matches_acknowledged_records_and_reports_queue_and_sync() {
    let dir = fixture();
    let server = start_ingest(&dir);
    let mut client = TcpStream::connect(server.addr()).unwrap();
    for record in records(1, 0, 32) {
        client
            .write_all(&encode_frame(record.series, record.sample))
            .unwrap();
    }
    let mut ack = [0; 8];
    let mut acknowledged = 0u64;
    for expected in 1..=32u64 {
        client.read_exact(&mut ack).unwrap();
        acknowledged = u64::from_le_bytes(ack);
        assert_eq!(acknowledged, expected);
    }
    report_header();
    println!(
        "queue_depth={QUEUE_DEPTH} observed_queue={}",
        server.queued_frames()
    );
    println!("sync_policy={SYNC_POLICY} acknowledged={acknowledged}");
    drop(client);
    drop(server);
    let reopened = IngestStore::open(&dir).unwrap();
    println!("reopened={}", reopened.accepted().len());
    assert_eq!(reopened.accepted().len() as u64, acknowledged);
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[repr(C)]
struct FileSizeLimit {
    current: u64,
    max: u64,
}

#[cfg(unix)]
#[test]
fn batch_flush_failure_keeps_accepted_empty() {
    if std::env::var_os("BB_FLUSH_CHILD").is_none() {
        // Pipes, not inherited files: the file size limit would block the child's own output.
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .env("BB_FLUSH_CHILD", "1")
            .args(["--exact", "batch_flush_failure_keeps_accepted_empty"])
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "child {}\n{}{}",
            child.status,
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    }
    unsafe { signal(25, 1) };
    let dir = fixture();
    let mut store = IngestStore::open(&dir).unwrap();
    set_file_size_limit(fs::metadata(dir.join("ingest.wal")).unwrap().len());
    assert!(store.append_buffered_batch(&records(1, 0, 2)).is_err());
    assert!(store.accepted().is_empty());
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn flush_failure_test_passes_with_output_in_a_file() {
    let dir = fixture();
    let log = dir.join("output.log");
    let file = fs::File::create(&log).unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "batch_flush_failure_keeps_accepted_empty"])
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .status()
        .unwrap();
    assert!(status.success(), "{}", fs::read_to_string(&log).unwrap());
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
fn set_file_size_limit(limit: u64) {
    let mut current = FileSizeLimit { current: 0, max: 0 };
    unsafe {
        getrlimit(1, &mut current);
        current.current = limit;
        setrlimit(1, &current);
    }
}

#[cfg(unix)]
extern "C" {
    fn getrlimit(resource: i32, limit: *mut FileSizeLimit) -> i32;
    fn setrlimit(resource: i32, limit: *const FileSizeLimit) -> i32;
    fn signal(sig: i32, handler: usize) -> usize;
}
