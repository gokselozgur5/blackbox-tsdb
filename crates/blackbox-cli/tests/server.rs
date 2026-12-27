use blackbox_cli::{
    encode_frame, IngestConfig, IngestGate, IngestSample, IngestServer, IngestStore,
    SAMPLE_FRAME_LEN,
};
use blackbox_wal::{Sample, SeriesId};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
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
        "blackbox-server-{}-{}",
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

#[test]
fn slow_engine_keeps_buffer_bounded_and_acks_in_order() {
    let dir = fixture();
    let gate = IngestGate::paused();
    let server = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: 2,
            gate: gate.clone(),
        },
    )
    .unwrap();
    let mut client = TcpStream::connect(server.addr()).unwrap();
    let writer = thread::spawn({
        let mut client = client.try_clone().unwrap();
        move || {
            for t_ns in 0..6 {
                client
                    .write_all(&encode_frame(SeriesId(1), sample(t_ns)))
                    .unwrap();
            }
        }
    });
    assert!(server.wait_for_queued(2));
    assert!(server.queued_frames() <= 2);
    client.set_nonblocking(true).unwrap();
    let mut ack = [0; 8];
    assert!(client.read(&mut ack).is_err());
    client.set_nonblocking(false).unwrap();
    gate.resume();
    writer.join().unwrap();
    for expected in 1..=6u64 {
        client.read_exact(&mut ack).unwrap();
        assert_eq!(u64::from_le_bytes(ack), expected);
    }
    assert_eq!(server.accepted().len(), 6);
    drop(client);
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn partial_frame_disconnect_leaves_no_incomplete_sample_after_restart() {
    let dir = fixture();
    let server = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: 2,
            gate: IngestGate::open(),
        },
    )
    .unwrap();
    let mut client = TcpStream::connect(server.addr()).unwrap();
    client
        .write_all(&encode_frame(SeriesId(1), sample(7)))
        .unwrap();
    let mut ack = [0; 8];
    client.read_exact(&mut ack).unwrap();
    assert_eq!(u64::from_le_bytes(ack), 1);
    let partial = encode_frame(SeriesId(1), sample(8));
    client.write_all(&partial[..7]).unwrap();
    drop(client);
    drop(server);

    let restarted = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: 2,
            gate: IngestGate::open(),
        },
    )
    .unwrap();
    let accepted = restarted.accepted();
    assert_eq!(accepted.len(), 1);
    assert_eq!(accepted[0].sample, sample(7));
    let wal = fs::read(dir.join("ingest.wal")).unwrap();
    assert_eq!(wal.len(), 16 + 26);
    drop(restarted);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dropping_server_while_client_connected_returns() {
    let dir = fixture();
    let server = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: 2,
            gate: IngestGate::open(),
        },
    )
    .unwrap();
    let client = TcpStream::connect(server.addr()).unwrap();
    assert!(server.wait_for_queued(0));
    let (done, finished) = mpsc::channel();
    thread::spawn(move || {
        drop(server);
        let _ = done.send(());
    });
    finished
        .recv_timeout(Duration::from_secs(2))
        .expect("server drop hung while client stayed connected");
    drop(client);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn restart_replays_accepted_samples_into_the_engine_head() {
    let dir = fixture();
    {
        let mut store = IngestStore::open(&dir).unwrap();
        for t_ns in 0..2048 {
            store
                .append(IngestSample {
                    series: SeriesId(1),
                    sample: sample(t_ns),
                })
                .unwrap();
        }
    }
    let mut store = IngestStore::open(&dir).unwrap();
    let overflow = store.append(IngestSample {
        series: SeriesId(1),
        sample: sample(2048),
    });
    assert!(overflow.is_err());
    assert_eq!(store.accepted().len(), 2048);
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wait_for_queued_reports_a_client_that_left_early() {
    let dir = fixture();
    let gate = IngestGate::paused();
    let server = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: 2,
            gate: gate.clone(),
        },
    )
    .unwrap();
    let mut client = TcpStream::connect(server.addr()).unwrap();
    client
        .write_all(&encode_frame(SeriesId(1), sample(1)))
        .unwrap();
    assert!(server.wait_for_queued(1));
    drop(client);
    assert!(!server.wait_for_queued(2));
    gate.resume();
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wait_for_queued_reports_a_malformed_frame() {
    let dir = fixture();
    let gate = IngestGate::paused();
    let server = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: 2,
            gate: gate.clone(),
        },
    )
    .unwrap();
    let mut client = TcpStream::connect(server.addr()).unwrap();
    client
        .write_all(&encode_frame(SeriesId(1), sample(1)))
        .unwrap();
    assert!(server.wait_for_queued(1));
    client.write_all(&[0xff; SAMPLE_FRAME_LEN]).unwrap();
    assert!(!server.wait_for_queued(2));
    drop(client);
    gate.resume();
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wait_for_queued_reports_a_refused_sample() {
    let dir = fixture();
    let gate = IngestGate::paused();
    let server = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: 4,
            gate: gate.clone(),
        },
    )
    .unwrap();
    let mut client = TcpStream::connect(server.addr()).unwrap();
    for t_ns in [5, 3] {
        client
            .write_all(&encode_frame(SeriesId(1), sample(t_ns)))
            .unwrap();
    }
    assert!(server.wait_for_queued(2));
    thread::scope(|scope| {
        let waiter = scope.spawn(|| server.wait_for_queued(3));
        thread::sleep(Duration::from_millis(50));
        gate.resume();
        assert!(!waiter.join().unwrap());
    });
    drop(client);
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wait_for_queued_reports_a_failed_sync() {
    let dir = fixture();
    let gate = IngestGate::paused();
    let server = IngestServer::start(
        &dir,
        IngestConfig {
            buffer_frames: 4,
            gate: gate.clone(),
        },
    )
    .unwrap();
    let mut client = TcpStream::connect(server.addr()).unwrap();
    client
        .write_all(&encode_frame(SeriesId(1), sample(1)))
        .unwrap();
    assert!(server.wait_for_queued(1));
    server.fail_next_sync();
    thread::scope(|scope| {
        let waiter = scope.spawn(|| server.wait_for_queued(2));
        thread::sleep(Duration::from_millis(50));
        gate.resume();
        assert!(!waiter.join().unwrap());
    });
    assert!(server.sync_failed());
    drop(client);
    drop(server);
    fs::remove_dir_all(dir).unwrap();
}
