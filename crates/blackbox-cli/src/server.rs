use crate::{
    queue::{FrameQueue, IngestGate},
    reader::read_sample,
    store::IngestStore,
};
use std::{
    io::{self, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
};

/// Local framed ingestion settings.
pub struct IngestConfig {
    pub buffer_frames: usize,
    pub gate: IngestGate,
}

struct LiveQueue {
    queue: Mutex<Option<Arc<FrameQueue>>>,
    ready: Condvar,
}

/// Loopback server that applies complete frames through a bounded queue.
pub struct IngestServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    live: Arc<LiveQueue>,
    store: Arc<Mutex<IngestStore>>,
    gate: IngestGate,
    worker: Option<JoinHandle<()>>,
}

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

fn spawn_worker(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    live: Arc<LiveQueue>,
    store: Arc<Mutex<IngestStore>>,
    gate: IngestGate,
    limit: usize,
) -> JoinHandle<()> {
    thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            let Ok((stream, _)) = listener.accept() else {
                break;
            };
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let queue = Arc::new(FrameQueue::new(limit));
            *live.queue.lock().expect("ingest queue") = Some(Arc::clone(&queue));
            live.ready.notify_all();
            let _ = serve_client(stream, &queue, &store, &gate);
            queue.close();
            *live.queue.lock().expect("ingest queue") = None;
        }
    })
}
