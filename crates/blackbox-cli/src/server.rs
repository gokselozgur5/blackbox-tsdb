use crate::{
    queue::{FrameQueue, IngestGate},
    reader::read_sample,
    store::IngestStore,
};
use std::{
    io::{self, Write},
    net::TcpStream,
    sync::{Arc, Mutex},
    thread,
};

/// Apply complete frames from one loopback client with ordered acknowledgments.
pub fn serve_client(
    mut stream: TcpStream,
    queue: &Arc<FrameQueue>,
    store: &Mutex<IngestStore>,
    gate: &IngestGate,
) -> io::Result<()> {
    let mut reader = stream.try_clone()?;
    let reader_queue = Arc::clone(queue);
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        while let Ok(Some(sample)) = read_sample(&mut reader, &mut buf) {
            if !reader_queue.push(sample) {
                break;
            }
        }
        reader_queue.close();
    });
    let mut seq = 0u64;
    while let Some(sample) = queue.pop() {
        gate.wait_until_open();
        store.lock().expect("ingest store").append(sample)?;
        seq += 1;
        stream.write_all(&seq.to_le_bytes())?;
    }
    let _ = reader.join();
    Ok(())
}
