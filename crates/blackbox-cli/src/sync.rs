use std::sync::{Arc, Condvar, Mutex};

/// Pause gate for ingest WAL synchronization.
#[derive(Clone)]
pub struct SyncGate {
    paused: Arc<(Mutex<bool>, Condvar)>,
}

impl SyncGate {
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
        *self.paused.0.lock().expect("sync gate") = true;
    }

    pub fn resume(&self) {
        *self.paused.0.lock().expect("sync gate") = false;
        self.paused.1.notify_all();
    }

    pub fn is_paused(&self) -> bool {
        *self.paused.0.lock().expect("sync gate")
    }

    pub fn wait_until_open(&self) {
        let mut paused = self.paused.0.lock().expect("sync gate");
        while *paused {
            paused = self.paused.1.wait(paused).expect("sync gate");
        }
    }
}
