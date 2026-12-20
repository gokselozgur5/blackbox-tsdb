use crate::{
    frame::{IngestSample, SAMPLE_FRAME_LEN},
    queue::{FrameQueue, IngestGate},
    reader::read_sample_staged,
    staging::{ClientStaging, StagingBudget},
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

/// Shared staging ceiling applied across concurrent ingest clients.
#[derive(Clone, Copy, Debug)]
pub struct StagingLimit {
    pub total_bytes: usize,
    pub client_bytes: usize,
}

const DEFAULT_STAGING_BYTES: usize = 16 * 1024 * 1024;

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
    staging: StagingBudget,
    worker: Option<JoinHandle<()>>,
}

/// Apply complete frames from one loopback client with ordered acknowledgments.
pub fn serve_client(
    mut stream: TcpStream,
    queue: &Arc<FrameQueue>,
    store: &Mutex<IngestStore>,
    gate: &IngestGate,
) -> io::Result<()> {
    let budget = StagingBudget::unbounded();
    serve_staged(stream, queue, store, gate, budget.client())
}

fn serve_staged(
    mut stream: TcpStream,
    queue: &Arc<FrameQueue>,
    store: &Mutex<IngestStore>,
    gate: &IngestGate,
    staging: ClientStaging,
) -> io::Result<()> {
    let mut reader = stream.try_clone()?;
    let reader_queue = Arc::clone(queue);
    let staging = Arc::new(staging);
    let reader_staging = Arc::clone(&staging);
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        while let Ok(Some(sample)) = read_sample_staged(&mut reader, &mut buf, &reader_staging) {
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
        staging.release(SAMPLE_FRAME_LEN);
        seq += 1;
        stream.write_all(&seq.to_le_bytes())?;
    }
    let _ = reader.join();
    Ok(())
}

impl IngestServer {
    pub fn start(dir: &Path, config: IngestConfig) -> io::Result<Self> {
        let frames = config.buffer_frames.max(1);
        let client_bytes = frames.saturating_add(2).saturating_mul(SAMPLE_FRAME_LEN);
        Self::start_with_staging(
            dir,
            config,
            StagingLimit {
                total_bytes: DEFAULT_STAGING_BYTES,
                client_bytes,
            },
        )
    }

    pub fn start_with_staging(
        dir: &Path,
        config: IngestConfig,
        limit: StagingLimit,
    ) -> io::Result<Self> {
        let store = Arc::new(Mutex::new(IngestStore::open(dir)?));
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let live = Arc::new(LiveQueue {
            queue: Mutex::new(None),
            client: Mutex::new(None),
            ready: Condvar::new(),
        });
        let staging = StagingBudget::new(limit.total_bytes, limit.client_bytes);
        let worker = spawn_worker(
            listener,
            Arc::clone(&stop),
            Arc::clone(&live),
            Arc::clone(&store),
            config.gate.clone(),
            config.buffer_frames.max(1),
            staging.clone(),
        );
        Ok(Self {
            addr,
            stop,
            live,
            store,
            gate: config.gate,
            staging,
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

    pub fn staging_used(&self) -> usize {
        self.staging.used()
    }

    pub fn wait_for_staging(&self, target: usize) {
        self.staging.wait_for_used(target);
    }
}

fn spawn_worker(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    live: Arc<LiveQueue>,
    store: Arc<Mutex<IngestStore>>,
    gate: IngestGate,
    limit: usize,
    staging: StagingBudget,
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
            let _ = serve_staged(stream, &queue, &store, &gate, staging.client());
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
