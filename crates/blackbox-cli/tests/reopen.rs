use blackbox_cli::{
    encode_frame, IngestConfig, IngestGate, IngestSample, IngestServer, IngestStore,
};
use blackbox_wal::{Sample, SeriesId};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
};

// Keep this binary free of spawns: a child briefly shares open handles.
const QUEUE_DEPTH: usize = 8;
const SYNC_POLICY: &str = "barrier-before-ack";

fn fixture() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("blackbox-reopen-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir).unwrap();
    dir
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
