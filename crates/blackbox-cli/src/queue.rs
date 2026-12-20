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
