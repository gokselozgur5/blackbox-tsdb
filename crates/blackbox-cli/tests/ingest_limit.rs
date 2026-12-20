use blackbox_cli::{
    encode_frame, IngestConfig, IngestGate, IngestServer, StagingLimit, SAMPLE_FRAME_LEN,
};
use blackbox_wal::{Sample, SeriesId};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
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

fn start(dir: &Path, gate: IngestGate) -> IngestServer {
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

#[test]
fn stalled_partial_batch_does_not_block_other_producers() {
    let dir = fixture();
    let server = start(&dir, IngestGate::open());
    let mut stalled = TcpStream::connect(server.addr()).unwrap();
    let partial = encode_frame(SeriesId(1), sample(1));
    stalled.write_all(&partial[..7]).unwrap();
    server.wait_for_staging(7);

    let mut first = TcpStream::connect(server.addr()).unwrap();
    first
        .write_all(&encode_frame(SeriesId(2), sample(2)))
        .unwrap();
    let mut second = TcpStream::connect(server.addr()).unwrap();
    second
        .write_all(&encode_frame(SeriesId(3), sample(3)))
        .unwrap();
    let mut ack = [0; 8];
    first.read_exact(&mut ack).unwrap();
    second.read_exact(&mut ack).unwrap();
    assert_eq!(server.accepted().len(), 2);
    assert!(server.staging_used() >= 7);
    assert!(server.staging_used() <= 4 * SAMPLE_FRAME_LEN);
    drop(stalled);
    drop(first);
    drop(second);
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_client_cannot_take_all_staging_and_disconnect_releases_it() {
    let dir = fixture();
    let gate = IngestGate::paused();
    let server = start(&dir, gate.clone());
    let mut hog = TcpStream::connect(server.addr()).unwrap();
    for t_ns in 0..8 {
        hog.write_all(&encode_frame(SeriesId(1), sample(t_ns)))
            .unwrap();
    }
    server.wait_for_staging(2 * SAMPLE_FRAME_LEN);
    assert!(server.staging_used() <= 2 * SAMPLE_FRAME_LEN);
    assert!(server.staging_used() < 4 * SAMPLE_FRAME_LEN);

    let mut other = TcpStream::connect(server.addr()).unwrap();
    other
        .write_all(&encode_frame(SeriesId(2), sample(9)))
        .unwrap();
    server.wait_for_staging(3 * SAMPLE_FRAME_LEN);
    assert!(server.staging_used() <= 4 * SAMPLE_FRAME_LEN);

    drop(hog);
    server.wait_for_staging_at_most(SAMPLE_FRAME_LEN);
    assert!(server.staging_used() <= SAMPLE_FRAME_LEN);
    gate.resume();
    drop(other);
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}
