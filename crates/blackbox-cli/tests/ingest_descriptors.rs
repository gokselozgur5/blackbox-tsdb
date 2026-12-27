//! The only test of its file: it uses up the descriptors of the whole process.

use blackbox_cli::{IngestConfig, IngestGate, IngestServer};
use std::{
    fs::{self, File},
    net::TcpStream,
    path::Path,
    sync::mpsc,
    thread,
    time::Duration,
};

fn start(dir: &Path) -> IngestServer {
    fs::create_dir(dir).unwrap();
    let config = IngestConfig {
        buffer_frames: 8,
        gate: IngestGate::open(),
    };
    let server = IngestServer::start(dir, config).unwrap();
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

    let _ = fs::remove_dir_all(idle_dir);
    let _ = fs::remove_dir_all(client_dir);
}
