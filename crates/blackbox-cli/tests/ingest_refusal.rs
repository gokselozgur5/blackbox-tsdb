use blackbox_cli::{encode_frame, IngestConfig, IngestGate, IngestSample, IngestServer};
use blackbox_wal::{Sample, SeriesId};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

fn fixture() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "blackbox-ingest-refusal-{}-{}",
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

fn connect(server: &IngestServer) -> TcpStream {
    let client = TcpStream::connect(server.addr()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    client
}

fn send(client: &mut TcpStream, series: u32, t_ns: i64) {
    client
        .write_all(&encode_frame(SeriesId(series), sample(t_ns)))
        .unwrap();
}

fn ack(client: &mut TcpStream) -> u64 {
    let mut ack = [0; 8];
    client.read_exact(&mut ack).unwrap();
    u64::from_le_bytes(ack)
}

#[test]
fn a_refused_sample_ends_only_its_own_client() {
    let dir = fixture();
    let server = start(&dir);
    let mut first = connect(&server);
    send(&mut first, 1, 5);
    assert_eq!(ack(&mut first), 1);
    send(&mut first, 1, 3);
    assert_eq!(first.read(&mut [0; 8]).unwrap(), 0);
    let mut second = connect(&server);
    send(&mut second, 2, 1);
    assert_eq!(ack(&mut second), 1);
    assert!(!server.sync_failed());
    let expected = [(1, 5), (2, 1)].map(|(series, t_ns)| IngestSample {
        series: SeriesId(series),
        sample: sample(t_ns),
    });
    assert_eq!(server.accepted(), expected);
    drop((first, second));
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_acknowledgment_ends_only_its_own_client() {
    let dir = fixture();
    let server = start(&dir);
    let mut first = connect(&server);
    send(&mut first, 1, 1);
    assert_eq!(first.peek(&mut [0; 8]).unwrap(), 8);
    server.pause_sync();
    send(&mut first, 1, 2);
    server.wait_for_accepted(2);
    // Closing with acknowledgment 1 unread resets the connection,
    // so the write of acknowledgment 2 fails.
    drop(first);
    server.resume_sync();
    let mut second = connect(&server);
    send(&mut second, 2, 1);
    assert_eq!(ack(&mut second), 1);
    assert!(!server.sync_failed());
    drop(second);
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}
