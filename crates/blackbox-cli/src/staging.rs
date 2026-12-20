use std::sync::{Arc, Condvar, Mutex};

/// Shared byte ceiling for partial frames and queued ingest samples.
#[derive(Clone)]
pub struct StagingBudget {
    inner: Arc<Inner>,
}

struct Inner {
    total: usize,
    client_limit: usize,
    used: Mutex<usize>,
    changed: Condvar,
}

impl StagingBudget {
    /// Builds a shared ceiling. One client cannot reserve the entire total.
    pub fn new(total: usize, client_limit: usize) -> Self {
        let total = total.max(1);
        let client_limit = if total == usize::MAX {
            client_limit.max(1)
        } else {
            client_limit.max(1).min(total.saturating_sub(1).max(1))
        };
        Self {
            inner: Arc::new(Inner {
                total,
                client_limit,
                used: Mutex::new(0),
                changed: Condvar::new(),
            }),
        }
    }

    /// Ceiling that does not constrain a single public `serve_client` call.
    pub fn unbounded() -> Self {
        Self::new(usize::MAX, usize::MAX)
    }

    pub fn used(&self) -> usize {
        *self.inner.used.lock().expect("staging budget")
    }

    pub fn total(&self) -> usize {
        self.inner.total
    }

    pub fn client_limit(&self) -> usize {
        self.inner.client_limit
    }

    pub fn wait_for_used(&self, target: usize) {
        let mut used = self.inner.used.lock().expect("staging budget");
        while *used < target {
            used = self.inner.changed.wait(used).expect("staging budget");
        }
    }

    pub fn client(&self) -> ClientStaging {
        ClientStaging {
            budget: self.clone(),
            held: Mutex::new(0),
        }
    }
}

/// Bytes reserved by one ingest client against the shared ceiling.
pub struct ClientStaging {
    budget: StagingBudget,
    held: Mutex<usize>,
}

impl ClientStaging {
    pub fn held(&self) -> usize {
        *self.held.lock().expect("client staging")
    }
}
