use blackbox_cli::{encode_frame, IngestConfig, IngestGate, IngestServer};
use blackbox_wal::{Sample, SeriesId};
use std::{
    fs,
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

fn fixture() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "blackbox-ingest-ack-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    dir
}

fn sample(t_ns: i64) -> Sample {
    Sample {
        t_ns,
        value: t_ns as f64,
    }
}

fn start(dir: &Path) -> IngestServer {
    IngestServer::start(
        dir,
        IngestConfig {
            buffer_frames: 8,
            gate: IngestGate::open(),
        },
    )
    .unwrap()
}

#[test]
fn paused_sync_reports_buffered_progress_before_durable_acks() {
    let dir = fixture();
    let server = start(&dir);
    server.pause_sync();
    let mut client = TcpStream::connect(server.addr()).unwrap();
    for t_ns in 0..3 {
        client
            .write_all(&encode_frame(SeriesId(1), sample(t_ns)))
            .unwrap();
    }
    server.wait_for_accepted(3);
    assert_eq!(server.accepted_seq(), 3);
    assert_eq!(server.confirmed_seq(), 0);
    client.set_nonblocking(true).unwrap();
    let mut ack = [0; 8];
    assert!(client.read(&mut ack).is_err());
    client.set_nonblocking(false).unwrap();
    server.resume_sync();
    for expected in 1..=3u64 {
        client.read_exact(&mut ack).unwrap();
        assert_eq!(u64::from_le_bytes(ack), expected);
    }
    assert_eq!(server.confirmed_seq(), 3);
    drop(client);
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_sync_keeps_the_last_confirmed_sequence() {
    let dir = fixture();
    let server = start(&dir);
    let mut client = TcpStream::connect(server.addr()).unwrap();
    client
        .write_all(&encode_frame(SeriesId(1), sample(1)))
        .unwrap();
    let mut ack = [0; 8];
    client.read_exact(&mut ack).unwrap();
    assert_eq!(u64::from_le_bytes(ack), 1);
    assert_eq!(server.confirmed_seq(), 1);
    server.fail_next_sync();
    client
        .write_all(&encode_frame(SeriesId(1), sample(2)))
        .unwrap();
    server.wait_for_sync_failure();
    assert_eq!(server.confirmed_seq(), 1);
    client.set_nonblocking(true).unwrap();
    assert!(client.read(&mut ack).is_err());
    drop(client);
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn drop_returns_when_a_client_connects_after_a_sync_failure() {
    let dir = fixture();
    let server = start(&dir);
    let mut first = TcpStream::connect(server.addr()).unwrap();
    server.fail_next_sync();
    first
        .write_all(&encode_frame(SeriesId(1), sample(1)))
        .unwrap();
    server.wait_for_sync_failure();
    thread::sleep(Duration::from_millis(300));
    let second = TcpStream::connect(server.addr()).unwrap();
    thread::sleep(Duration::from_millis(300));
    let (done_tx, done_rx) = mpsc::channel();
    thread::spawn(move || {
        drop(server);
        done_tx.send(()).unwrap();
    });
    assert!(done_rx.recv_timeout(Duration::from_secs(5)).is_ok());
    drop(first);
    drop(second);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_client_after_a_sync_failure_is_released_when_it_stops_sending() {
    let dir = fixture();
    let server = start(&dir);
    let mut first = TcpStream::connect(server.addr()).unwrap();
    server.fail_next_sync();
    first
        .write_all(&encode_frame(SeriesId(1), sample(1)))
        .unwrap();
    server.wait_for_sync_failure();
    let mut late = TcpStream::connect(server.addr()).unwrap();
    late.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    late.shutdown(Shutdown::Write).unwrap();
    let read = late.read(&mut [0; 1]);
    assert!(matches!(read, Ok(0)), "{read:?}");
    drop(first);
    drop(late);
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
fn open_descriptors() -> usize {
    fs::read_dir("/dev/fd").unwrap().count()
}

#[cfg(unix)]
#[test]
fn finished_clients_release_their_descriptors() {
    let dir = fixture();
    let server = start(&dir);
    let limit = open_descriptors() + 20;
    for t_ns in 0..50 {
        let mut client = TcpStream::connect(server.addr()).unwrap();
        client
            .write_all(&encode_frame(SeriesId(1), sample(t_ns)))
            .unwrap();
        client.read_exact(&mut [0; 8]).unwrap();
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while open_descriptors() > limit && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let open = open_descriptors();
    assert!(open <= limit, "{open} descriptors open, limit {limit}");
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}
