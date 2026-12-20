use blackbox_cli::{
    encode_frame, IngestConfig, IngestGate, IngestServer, StagingLimit, SAMPLE_FRAME_LEN,
};
use blackbox_wal::{Sample, SeriesId};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

fn fixture() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "blackbox-ingest-limit-{}-{}",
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

fn start(dir: &PathBuf, gate: IngestGate) -> IngestServer {
    IngestServer::start_with_staging(
        dir,
        IngestConfig {
            buffer_frames: 8,
            gate,
        },
        StagingLimit {
            total_bytes: 4 * SAMPLE_FRAME_LEN,
            client_bytes: 2 * SAMPLE_FRAME_LEN,
        },
    )
    .unwrap()
}
