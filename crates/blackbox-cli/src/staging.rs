use std::sync::{Arc, Mutex};

/// Shared byte ceiling for partial frames and queued ingest samples.
#[derive(Clone)]
pub struct StagingBudget {
    inner: Arc<Inner>,
}

struct Inner {
    total: usize,
    client_limit: usize,
    used: Mutex<usize>,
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
            }),
        }
    }

    pub fn used(&self) -> usize {
        *self.inner.used.lock().expect("staging budget")
    }
}
