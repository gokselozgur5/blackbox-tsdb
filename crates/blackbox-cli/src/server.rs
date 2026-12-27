use crate::{
    frame::{decode_payload, IngestSample, SAMPLE_FRAME_LEN, SAMPLE_PAYLOAD_LEN},
    hangup::peer_hung_up,
    queue::{FrameQueue, IngestGate},
    reader::read_sample_staged,
    staging::{ClientStaging, StagingBudget},
    store::{ApplySession, IngestStore},
    sync::SyncGate,
};
use std::{
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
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
const EMPTY_QUEUE_BARRIER_WAIT: Duration = Duration::from_micros(2_000);

struct LiveQueue {
    queues: Mutex<Vec<Arc<FrameQueue>>>,
    clients: Mutex<Vec<(Arc<FrameQueue>, TcpStream)>>,
    ready: Condvar,
}

struct SharedProgress {
    accepted: Mutex<Vec<IngestSample>>,
    accepted_seq: AtomicU64,
    confirmed_seq: AtomicU64,
    sync_failed: AtomicBool,
}

impl SharedProgress {
    fn publish(&self, session: &ApplySession<'_>) {
        if self.accepted_seq.load(Ordering::SeqCst) == session.accepted_seq()
            && self.confirmed_seq.load(Ordering::SeqCst) == session.confirmed_seq()
            && self.sync_failed.load(Ordering::SeqCst) == session.sync_failed()
        {
            return;
        }
        let mut accepted = self.accepted.lock().expect("ingest progress");
        let start = accepted.len();
        if start < session.accepted().len() {
            accepted.extend_from_slice(&session.accepted()[start..]);
        }
        drop(accepted);
        self.accepted_seq
            .store(session.accepted_seq(), Ordering::SeqCst);
        self.confirmed_seq
            .store(session.confirmed_seq(), Ordering::SeqCst);
        self.sync_failed
            .store(session.sync_failed(), Ordering::SeqCst);
    }
}

struct ApplyClient {
    queue: Arc<FrameQueue>,
    stream: TcpStream,
    staging: Arc<ClientStaging>,
    pending: Vec<u64>,
    seq: u64,
    live: Arc<LiveQueue>,
}

impl Drop for ApplyClient {
    fn drop(&mut self) {
        self.queue.close();
        self.live
            .queues
            .lock()
            .expect("ingest queue")
            .retain(|queue| !Arc::ptr_eq(queue, &self.queue));
        self.live
            .clients
            .lock()
            .expect("ingest client")
            .retain(|(queue, _)| !Arc::ptr_eq(queue, &self.queue));
        self.live.ready.notify_all();
    }
}

/// Loopback server that applies complete frames through a bounded queue.
///
/// An error that belongs to one client, such as a sample the store refuses, ends
/// only that client, which sees the end of its stream. Only a failed sync stops
/// the server from applying samples for every client.
pub struct IngestServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    live: Arc<LiveQueue>,
    progress: Arc<SharedProgress>,
    gate: IngestGate,
    sync: SyncGate,
    staging: StagingBudget,
    /// Descriptor held back so that drop can still open its wake-up connection.
    spare: Option<TcpListener>,
    worker: Option<JoinHandle<()>>,
    apply: Option<JoinHandle<()>>,
}

/// Apply complete frames from one loopback client with ordered acknowledgments.
pub fn serve_client(
    stream: TcpStream,
    queue: &Arc<FrameQueue>,
    store: &Mutex<IngestStore>,
    gate: &IngestGate,
) -> io::Result<()> {
    let budget = StagingBudget::unbounded();
    serve_staged(stream, queue, store, gate, Arc::new(budget.client()), true)
}

fn serve_staged(
    mut stream: TcpStream,
    queue: &Arc<FrameQueue>,
    store: &Mutex<IngestStore>,
    gate: &IngestGate,
    staging: Arc<ClientStaging>,
    start_reader: bool,
) -> io::Result<()> {
    let reader = if start_reader {
        let mut reader = stream.try_clone()?;
        let reader_queue = Arc::clone(queue);
        let reader_staging = Arc::clone(&staging);
        Some(thread::spawn(move || {
            let mut buf = Vec::new();
            while let Ok(Some(sample)) = read_sample_staged(&mut reader, &mut buf, &reader_staging)
            {
                if !reader_queue.push(sample) {
                    break;
                }
            }
            reader_staging.release(reader_staging.held());
            reader_queue.close();
        }))
    } else {
        None
    };
    let mut seq = 0u64;
    let mut pending = Vec::new();
    let mut staged = Vec::new();
    let sync = store.lock().expect("ingest store").sync_gate();
    loop {
        let sample = match queue.try_pop() {
            Some(Some(sample)) => sample,
            Some(None) => break,
            None if sync.is_paused() => {
                sync.wait_timeout(Duration::from_millis(25));
                if !sync.is_paused() {
                    confirm_pending(&mut stream, store, &mut pending)?;
                }
                continue;
            }
            None => match queue.pop() {
                Some(sample) => sample,
                None => break,
            },
        };
        gate.wait_until_open();
        let mut batch = vec![sample];
        while let Some(Some(next)) = queue.try_pop() {
            batch.push(next);
        }
        staged.extend(batch.iter().copied());
        flush_staged_records(store, &mut staged)?;
        for _ in &batch {
            staging.release(SAMPLE_FRAME_LEN);
            seq += 1;
            pending.push(seq);
        }
        if !sync.is_paused() {
            let wait_started = std::time::Instant::now();
            while queue.is_empty() && wait_started.elapsed() < EMPTY_QUEUE_BARRIER_WAIT {
                thread::yield_now();
            }
            if queue.is_empty() {
                confirm_pending(&mut stream, store, &mut pending)?;
            }
        }
    }
    sync.wait_until_open();
    flush_staged_records(store, &mut staged)?;
    confirm_pending(&mut stream, store, &mut pending)?;
    if let Some(reader) = reader {
        let _ = reader.join();
    }
    Ok(())
}

fn confirm_pending(
    stream: &mut TcpStream,
    store: &Mutex<IngestStore>,
    pending: &mut Vec<u64>,
) -> io::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    store.lock().expect("ingest store").barrier()?;
    let mut bytes = Vec::with_capacity(pending.len().saturating_mul(8));
    for seq in pending.drain(..) {
        bytes.extend_from_slice(&seq.to_le_bytes());
    }
    stream.write_all(&bytes)?;
    Ok(())
}

const STAGED_DRAIN_BATCH: usize = 9;

fn flush_staged_records(
    store: &Mutex<IngestStore>,
    staged: &mut Vec<IngestSample>,
) -> io::Result<()> {
    if staged.is_empty() {
        return Ok(());
    }
    let mut ingest = store.lock().expect("ingest store");
    ingest.append_buffered_chunks(staged, STAGED_DRAIN_BATCH)?;
    staged.clear();
    Ok(())
}

impl IngestServer {
    pub fn start(dir: &Path, config: IngestConfig) -> io::Result<Self> {
        let frames = config.buffer_frames.max(1);
        let client_bytes = frames
            .saturating_add(2)
            .saturating_mul(SAMPLE_FRAME_LEN)
            .max(64 * 1024);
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
        let sync = SyncGate::open();
        let store = IngestStore::open_with_sync(dir, sync.clone())?;
        let recovered = store.accepted().to_vec();
        let recovered_seq = recovered.len() as u64;
        let progress = Arc::new(SharedProgress {
            accepted: Mutex::new(recovered),
            accepted_seq: AtomicU64::new(recovered_seq),
            confirmed_seq: AtomicU64::new(recovered_seq),
            sync_failed: AtomicBool::new(false),
        });
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let spare = listener.try_clone()?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let live = Arc::new(LiveQueue {
            queues: Mutex::new(Vec::new()),
            clients: Mutex::new(Vec::new()),
            ready: Condvar::new(),
        });
        let staging = StagingBudget::new(limit.total_bytes, limit.client_bytes);
        let (client_tx, client_rx) = mpsc::channel();
        let apply = spawn_apply(
            store,
            client_rx,
            Arc::clone(&stop),
            Arc::clone(&progress),
            config.gate.clone(),
        );
        let worker = spawn_worker(
            listener,
            Arc::clone(&stop),
            Arc::clone(&live),
            client_tx,
            config.buffer_frames.max(1),
            staging.clone(),
        );
        Ok(Self {
            addr,
            stop,
            live,
            progress,
            gate: config.gate,
            sync,
            staging,
            spare: Some(spare),
            worker: Some(worker),
            apply: Some(apply),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn queued_frames(&self) -> usize {
        self.live
            .queues
            .lock()
            .expect("ingest queue")
            .iter()
            .map(|queue| queue.len())
            .sum()
    }

    /// Waits for a client queue, then for `target` frames in it.
    ///
    /// Returns `true` when the target is reached and `false` when the queue
    /// is closed below it, because the client has left, sent a malformed
    /// frame or sent a sample that the store refuses, or because a sync has
    /// failed.
    pub fn wait_for_queued(&self, target: usize) -> bool {
        let mut queues = self.live.queues.lock().expect("ingest queue");
        while queues.is_empty() {
            queues = self.live.ready.wait(queues).expect("ingest queue");
        }
        let queue = Arc::clone(queues.first().expect("live queue"));
        drop(queues);
        queue.wait_for_len(target)
    }

    pub fn accepted(&self) -> Vec<IngestSample> {
        self.progress
            .accepted
            .lock()
            .expect("ingest progress")
            .clone()
    }

    pub fn staging_used(&self) -> usize {
        self.staging.used()
    }

    pub fn wait_for_staging(&self, target: usize) {
        self.staging.wait_for_used(target);
    }

    pub fn wait_for_staging_at_most(&self, target: usize) {
        self.staging.wait_until_at_most(target);
    }

    pub fn pause_sync(&self) {
        self.sync.pause();
    }

    pub fn resume_sync(&self) {
        self.sync.resume();
    }

    pub fn fail_next_sync(&self) {
        self.sync.fail_next();
    }

    pub fn accepted_seq(&self) -> u64 {
        self.progress.accepted_seq.load(Ordering::SeqCst)
    }

    pub fn confirmed_seq(&self) -> u64 {
        self.progress.confirmed_seq.load(Ordering::SeqCst)
    }

    pub fn sync_failed(&self) -> bool {
        self.progress.sync_failed.load(Ordering::SeqCst)
    }

    pub fn wait_for_accepted(&self, target: u64) {
        while self.accepted_seq() < target {
            thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn wait_for_sync_failure(&self) {
        while !self.sync_failed() {
            thread::sleep(Duration::from_millis(5));
        }
    }
}

fn apply_client(
    session: &mut ApplySession<'_>,
    client: &mut ApplyClient,
    sync: &SyncGate,
    progress: &SharedProgress,
) -> io::Result<bool> {
    let mut batch = Vec::new();
    let mut closed = false;
    loop {
        match client.queue.try_pop() {
            Some(Some(sample)) => batch.push(sample),
            Some(None) => {
                closed = true;
                break;
            }
            None => break,
        }
    }
    if !batch.is_empty() {
        session.append_chunks(&batch, batch.len().max(1))?;
        client
            .staging
            .release(batch.len().saturating_mul(SAMPLE_FRAME_LEN));
        for _ in &batch {
            client.seq += 1;
            client.pending.push(client.seq);
        }
    }
    if !closed && !sync.is_paused() && client.queue.is_empty() && !client.pending.is_empty() {
        let wait_started = std::time::Instant::now();
        while client.queue.is_empty() && wait_started.elapsed() < EMPTY_QUEUE_BARRIER_WAIT {
            thread::yield_now();
        }
    }
    if !sync.is_paused() && (closed || client.queue.is_empty()) && !client.pending.is_empty() {
        session.barrier()?;
        progress.publish(session);
        let mut bytes = Vec::with_capacity(client.pending.len().saturating_mul(8));
        for seq in client.pending.drain(..) {
            bytes.extend_from_slice(&seq.to_le_bytes());
        }
        client.stream.write_all(&bytes)?;
    }
    if closed {
        if !client.pending.is_empty() {
            sync.wait_until_open();
            session.barrier()?;
            progress.publish(session);
            let mut bytes = Vec::with_capacity(client.pending.len().saturating_mul(8));
            for seq in client.pending.drain(..) {
                bytes.extend_from_slice(&seq.to_le_bytes());
            }
            client.stream.write_all(&bytes)?;
        }
        Ok(true)
    } else {
        Ok(false)
    }
}

fn take_waiting_clients(
    clients: &mpsc::Receiver<ApplyClient>,
    live_clients: &mut Vec<ApplyClient>,
) {
    while let Ok(client) = clients.try_recv() {
        live_clients.push(client);
    }
}

fn spawn_apply(
    mut store: IngestStore,
    clients: mpsc::Receiver<ApplyClient>,
    _stop: Arc<AtomicBool>,
    progress: Arc<SharedProgress>,
    gate: IngestGate,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let _ = store.with_apply_session(|session| {
            let mut live_clients = Vec::new();
            let mut failed = None;
            loop {
                if live_clients.is_empty() {
                    match clients.recv() {
                        Ok(client) => live_clients.push(client),
                        Err(_) => {
                            take_waiting_clients(&clients, &mut live_clients);
                            break;
                        }
                    }
                }
                take_waiting_clients(&clients, &mut live_clients);
                gate.wait_until_open();
                take_waiting_clients(&clients, &mut live_clients);
                let sync = session.sync_gate();
                let mut index = 0;
                while index < live_clients.len() {
                    match apply_client(session, &mut live_clients[index], &sync, &progress) {
                        Ok(done) => {
                            progress.publish(session);
                            if done {
                                drop(live_clients.swap_remove(index));
                            } else {
                                index += 1;
                            }
                        }
                        Err(error) => {
                            progress.publish(session);
                            let client = live_clients.swap_remove(index);
                            if session.sync_failed() {
                                drop(client);
                                failed = Some(error);
                                take_waiting_clients(&clients, &mut live_clients);
                                break;
                            }
                            let _ = client.stream.shutdown(Shutdown::Both);
                            drop(client);
                        }
                    }
                }
                if failed.is_some() {
                    break;
                }
                if sync.is_paused() {
                    sync.wait_timeout(Duration::from_millis(5));
                } else if live_clients.iter().all(|client| client.queue.is_empty()) {
                    thread::yield_now();
                }
            }
            take_waiting_clients(&clients, &mut live_clients);
            live_clients.clear();
            match failed {
                Some(error) => Err(error),
                None => Ok(()),
            }
        });
    })
}

fn retry_staged_read(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn read_staged_client(reader: &mut TcpStream, queue: &FrameQueue, staging: &ClientStaging) {
    let _ = reader.set_read_timeout(Some(Duration::from_millis(25)));
    let (mut buf, mut tmp) = (Vec::new(), [0u8; 8192]);
    loop {
        let mut offset = 0;
        while buf.len().saturating_sub(offset) >= SAMPLE_FRAME_LEN {
            let frame = &buf[offset..offset + SAMPLE_FRAME_LEN];
            let len = u32::from_le_bytes(frame[..4].try_into().expect("length prefix"));
            let Some(sample) = decode_payload(&frame[4..]).filter(|_| len == SAMPLE_PAYLOAD_LEN)
            else {
                return;
            };
            offset += SAMPLE_FRAME_LEN;
            if !queue.push(sample) {
                return;
            }
        }
        buf.drain(..offset);
        if staging.is_closed() {
            return;
        }
        match reader.peek(&mut tmp[..1]) {
            Ok(0) => return,
            Ok(_) => match staging.try_reserve_upto(tmp.len()) {
                Some(0) => return,
                Some(cap) => match reader.read(&mut tmp[..cap]) {
                    Ok(0) => return staging.release(cap),
                    Ok(n) => {
                        staging.release(cap - n);
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    Err(error) if retry_staged_read(&error) => staging.release(cap),
                    Err(_) => return staging.release(cap),
                },
                None if peer_hung_up(reader).unwrap_or(true) => return,
                None => staging.wait_timeout(Duration::from_millis(25)),
            },
            Err(error) if retry_staged_read(&error) => {}
            Err(_) => return,
        }
    }
}

/// Returns the next accepted value, or `None` once `stop` is set.
///
/// Every error of `accept` is treated as passing: the call is made again after a
/// short pause, so only `stop` ends the caller's loop.
fn next_client<T>(stop: &AtomicBool, mut accept: impl FnMut() -> io::Result<T>) -> Option<T> {
    while !stop.load(Ordering::SeqCst) {
        match accept() {
            Ok(next) => return Some(next),
            Err(_) => thread::sleep(Duration::from_millis(5)),
        }
    }
    None
}

fn spawn_worker(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    live: Arc<LiveQueue>,
    clients: mpsc::Sender<ApplyClient>,
    limit: usize,
    staging: StagingBudget,
) -> JoinHandle<()> {
    thread::spawn(move || {
        while let Some((stream, _)) = next_client(&stop, || listener.accept()) {
            let _ = stream.set_nodelay(true);
            let queue = Arc::new(FrameQueue::new(limit));
            if let Ok(client) = stream.try_clone() {
                let entry = (Arc::clone(&queue), client);
                live.clients.lock().expect("ingest client").push(entry);
            }
            if stop.load(Ordering::SeqCst) {
                for (_, client) in live.clients.lock().expect("ingest client").drain(..) {
                    let _ = client.shutdown(Shutdown::Both);
                }
                break;
            }
            live.queues
                .lock()
                .expect("ingest queue")
                .push(Arc::clone(&queue));
            live.ready.notify_all();
            let client = ApplyClient {
                queue,
                stream,
                staging: Arc::new(staging.client()),
                live: Arc::clone(&live),
                pending: Vec::new(),
                seq: 0,
            };
            let mut reader = match client.stream.try_clone() {
                Ok(reader) => reader,
                Err(_) => continue,
            };
            let reader_queue = Arc::clone(&client.queue);
            let reader_staging = Arc::clone(&client.staging);
            thread::spawn(move || {
                read_staged_client(&mut reader, &reader_queue, &reader_staging);
                reader_staging.release(reader_staging.held());
                reader_queue.close();
            });
            let _ = clients.send(client);
        }
    })
}

impl Drop for IngestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.gate.resume();
        self.sync.resume();
        self.staging.close();
        for queue in self.live.queues.lock().expect("ingest queue").iter() {
            queue.close();
        }
        for (_, client) in self.live.clients.lock().expect("ingest client").iter() {
            let _ = client.shutdown(Shutdown::Both);
        }
        drop(self.spare.take());
        let _ = TcpStream::connect(self.addr);
        if let Some(worker) = self.worker.take() {
            // Another thread may have taken the released descriptor first.
            while !worker.is_finished() {
                thread::sleep(Duration::from_millis(5));
                let _ = TcpStream::connect(self.addr);
            }
            let _ = worker.join();
        }
        if let Some(apply) = self.apply.take() {
            let _ = apply.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_accept_is_tried_again_until_stop() {
        let stop = AtomicBool::new(false);
        let mut calls = 0;
        let started = std::time::Instant::now();
        let next = next_client(&stop, || {
            calls += 1;
            match calls {
                1 | 2 => Err(io::Error::other("accept")),
                _ => Ok(7),
            }
        });
        assert_eq!((next, calls), (Some(7), 3));
        assert!(started.elapsed() >= Duration::from_millis(10));

        stop.store(true, Ordering::SeqCst);
        let mut calls = 0;
        let next = next_client(&stop, || {
            calls += 1;
            Ok(7)
        });
        assert_eq!((next, calls), (None, 0));

        stop.store(false, Ordering::SeqCst);
        let mut calls = 0;
        let next: Option<u32> = next_client(&stop, || {
            calls += 1;
            assert!(calls < 5, "stop was not read again");
            if calls == 2 {
                stop.store(true, Ordering::SeqCst);
            }
            Err(io::Error::other("accept"))
        });
        assert_eq!((next, calls), (None, 2));
    }
}
