//! The only test of its file: it uses up the descriptors of the whole process.

use blackbox_cli::{IngestConfig, IngestGate, IngestServer};
use std::{
    fs::{self, File},
    net::TcpStream,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};

fn config() -> IngestConfig {
    IngestConfig {
        buffer_frames: 8,
        gate: IngestGate::open(),
    }
}

fn start(dir: &Path) -> IngestServer {
    fs::create_dir(dir).unwrap();
    let server = IngestServer::start(dir, config()).unwrap();
    thread::sleep(Duration::from_millis(100));
    server
}

fn fill_descriptor_table() -> Vec<File> {
    let mut files = Vec::new();
    while let Ok(file) = File::open("/dev/null") {
        files.push(file);
    }
    files
}

fn drop_in_thread(server: IngestServer) -> bool {
    let (done_tx, done_rx) = mpsc::channel();
    thread::spawn(move || {
        drop(server);
        let _ = done_tx.send(());
    });
    done_rx.recv_timeout(Duration::from_secs(5)).is_ok()
}

#[test]
fn drop_returns_when_no_descriptor_is_free() {
    let base = std::env::temp_dir().join(format!("blackbox-ingest-fds-{}", std::process::id()));

    let idle_dir = base.with_extension("idle");
    let server = start(&idle_dir);
    let files = fill_descriptor_table();
    let returned = drop_in_thread(server);
    drop(files);
    assert!(returned, "drop hung with a full table and no client");

    let client_dir = base.with_extension("client");
    let server = start(&client_dir);
    let addr = server.addr();
    let mut files = fill_descriptor_table();
    files.pop();
    let client = TcpStream::connect(addr);
    thread::sleep(Duration::from_millis(100));
    let returned = drop_in_thread(server);
    drop(files);
    assert!(client.is_ok(), "the released descriptor was not usable");
    assert!(returned, "drop hung with a full table after a client");

    let thief_dir = base.with_extension("thief");
    fs::create_dir(&thief_dir).unwrap();
    let mut hung = 0;
    for _ in 0..30 {
        let server = IngestServer::start(&thief_dir, config()).unwrap();
        thread::sleep(Duration::from_millis(20));
        let files = fill_descriptor_table();
        // Takes the first released descriptor and gives it back 50 ms later.
        let stop = Arc::new(AtomicBool::new(false));
        let thief_stop = Arc::clone(&stop);
        let thief = thread::spawn(move || {
            while !thief_stop.load(Ordering::SeqCst) {
                if let Ok(taken) = File::open("/dev/null") {
                    thread::sleep(Duration::from_millis(50));
                    drop(taken);
                    return;
                }
            }
        });
        thread::sleep(Duration::from_millis(5));
        let returned = drop_in_thread(server);
        stop.store(true, Ordering::SeqCst);
        let _ = thief.join();
        drop(files);
        if !returned {
            hung += 1;
            break;
        }
    }
    assert_eq!(hung, 0, "drop hung while another thread took descriptors");

    let retry_dir = base.with_extension("retry");
    fs::create_dir(&retry_dir).unwrap();
    let mut files = fill_descriptor_table();
    let mut refused = 0;
    for _ in 0..300 {
        // Two free descriptors: one for the log, one for the listener.
        files.truncate(files.len() - 2);
        let first = IngestServer::start(&retry_dir, config());
        files.truncate(files.len() - 8);
        if first.is_err() && IngestServer::start(&retry_dir, config()).is_err() {
            refused += 1;
        }
        drop(first);
        files.extend(fill_descriptor_table());
    }
    drop(files);
    assert_eq!(refused, 0, "a failed start still held the ingest log");

    let _ = fs::remove_dir_all(idle_dir);
    let _ = fs::remove_dir_all(client_dir);
    let _ = fs::remove_dir_all(thief_dir);
    let _ = fs::remove_dir_all(retry_dir);
}
