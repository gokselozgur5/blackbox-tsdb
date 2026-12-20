use crate::frame::IngestSample;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};

/// Pause gate used to stall engine application during backpressure tests.
#[derive(Clone)]
pub struct IngestGate {
    paused: Arc<(Mutex<bool>, Condvar)>,
}

impl IngestGate {
    pub fn open() -> Self {
        Self::new(false)
    }

    pub fn paused() -> Self {
        Self::new(true)
    }

    fn new(paused: bool) -> Self {
        Self {
            paused: Arc::new((Mutex::new(paused), Condvar::new())),
        }
    }

    pub fn pause(&self) {
        *self.paused.0.lock().expect("ingest gate") = true;
    }

    pub fn resume(&self) {
        *self.paused.0.lock().expect("ingest gate") = false;
        self.paused.1.notify_all();
    }

    pub fn wait_until_open(&self) {
        let mut paused = self.paused.0.lock().expect("ingest gate");
        while *paused {
            paused = self.paused.1.wait(paused).expect("ingest gate");
        }
    }
}

/// Bounded queue of complete frames waiting for the engine.
pub struct FrameQueue {
    limit: usize,
    frames: Mutex<VecDeque<IngestSample>>,
    changed: Condvar,
}

impl FrameQueue {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            frames: Mutex::new(VecDeque::new()),
            changed: Condvar::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.frames.lock().expect("ingest queue").len()
    }

    pub fn push(&self, sample: IngestSample) {
        let mut frames = self.frames.lock().expect("ingest queue");
        while frames.len() >= self.limit {
            frames = self.changed.wait(frames).expect("ingest queue");
        }
        frames.push_back(sample);
        self.changed.notify_all();
    }

    pub fn pop(&self) -> IngestSample {
        let mut frames = self.frames.lock().expect("ingest queue");
        loop {
            if let Some(sample) = frames.pop_front() {
                self.changed.notify_all();
                return sample;
            }
            frames = self.changed.wait(frames).expect("ingest queue");
        }
    }

    pub fn wait_for_len(&self, target: usize) {
        let mut frames = self.frames.lock().expect("ingest queue");
        while frames.len() < target {
            frames = self.changed.wait(frames).expect("ingest queue");
        }
    }
}
