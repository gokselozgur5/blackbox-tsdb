use crate::{
    frame::IngestSample,
    queue::{FrameQueue, IngestGate},
    reader::read_sample,
    store::IngestStore,
};
use std::{
    io::{self, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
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
    client: Mutex<Option<TcpStream>>,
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

impl IngestServer {
    pub fn start(dir: &Path, config: IngestConfig) -> io::Result<Self> {
        let store = Arc::new(Mutex::new(IngestStore::open(dir)?));
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let live = Arc::new(LiveQueue {
            queue: Mutex::new(None),
            client: Mutex::new(None),
            ready: Condvar::new(),
        });
        let worker = spawn_worker(
            listener,
            Arc::clone(&stop),
            Arc::clone(&live),
            Arc::clone(&store),
            config.gate.clone(),
            config.buffer_frames.max(1),
        );
        Ok(Self {
            addr,
            stop,
            live,
            store,
            gate: config.gate,
            worker: Some(worker),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn queued_frames(&self) -> usize {
        self.live
            .queue
            .lock()
            .expect("ingest queue")
            .as_ref()
            .map_or(0, |queue| queue.len())
    }

    pub fn wait_for_queued(&self, target: usize) {
        let mut slot = self.live.queue.lock().expect("ingest queue");
        while slot.is_none() {
            slot = self.live.ready.wait(slot).expect("ingest queue");
        }
        let queue = Arc::clone(slot.as_ref().expect("live queue"));
        drop(slot);
        queue.wait_for_len(target);
    }

    pub fn accepted(&self) -> Vec<IngestSample> {
        self.store.lock().expect("ingest store").accepted().to_vec()
    }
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
            *live.client.lock().expect("ingest client") = stream.try_clone().ok();
            if stop.load(Ordering::SeqCst) {
                if let Some(client) = live.client.lock().expect("ingest client").take() {
                    let _ = client.shutdown(Shutdown::Both);
                }
                break;
            }
            let queue = Arc::new(FrameQueue::new(limit));
            *live.queue.lock().expect("ingest queue") = Some(Arc::clone(&queue));
            live.ready.notify_all();
            let _ = serve_client(stream, &queue, &store, &gate);
            queue.close();
            *live.queue.lock().expect("ingest queue") = None;
            *live.client.lock().expect("ingest client") = None;
        }
    })
}

impl Drop for IngestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.gate.resume();
        if let Some(queue) = self.live.queue.lock().expect("ingest queue").clone() {
            queue.close();
        }
        if let Some(client) = self.live.client.lock().expect("ingest client").take() {
            let _ = client.shutdown(Shutdown::Both);
        }
        let _ = TcpStream::connect(self.addr);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
