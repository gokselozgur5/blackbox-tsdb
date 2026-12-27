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
