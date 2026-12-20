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
    closed: Mutex<bool>,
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
                closed: Mutex::new(false),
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

    pub fn wait_until_at_most(&self, target: usize) {
        let mut used = self.inner.used.lock().expect("staging budget");
        while *used > target {
            used = self.inner.changed.wait(used).expect("staging budget");
        }
    }

    pub fn close(&self) {
        *self.inner.closed.lock().expect("staging budget") = true;
        self.inner.changed.notify_all();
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

    pub fn is_closed(&self) -> bool {
        *self.budget.inner.closed.lock().expect("staging budget")
    }

    pub fn wait_timeout(&self, timeout: std::time::Duration) {
        let used = self.budget.inner.used.lock().expect("staging budget");
        let _ = self
            .budget
            .inner
            .changed
            .wait_timeout(used, timeout)
            .expect("staging budget");
    }

    /// Reserves up to `want` bytes when room is immediately available.
    pub fn try_reserve_upto(&self, want: usize) -> Option<usize> {
        let want = want.max(1);
        let inner = &self.budget.inner;
        if *inner.closed.lock().expect("staging budget") {
            return Some(0);
        }
        let mut used = inner.used.lock().expect("staging budget");
        let mut held = self.held.lock().expect("client staging");
        let room = inner
            .client_limit
            .saturating_sub(*held)
            .min(inner.total.saturating_sub(*used));
        if room == 0 {
            return None;
        }
        let take = want.min(room);
        *held += take;
        *used += take;
        drop(held);
        drop(used);
        inner.changed.notify_all();
        Some(take)
    }

    /// Reserves up to `want` bytes, waiting until at least one byte fits.
    pub fn reserve_upto(&self, want: usize) -> usize {
        let want = want.max(1);
        let inner = &self.budget.inner;
        let mut used = inner.used.lock().expect("staging budget");
        loop {
            if *inner.closed.lock().expect("staging budget") {
                return 0;
            }
            let mut held = self.held.lock().expect("client staging");
            let room = inner
                .client_limit
                .saturating_sub(*held)
                .min(inner.total.saturating_sub(*used));
            if room > 0 {
                let take = want.min(room);
                *held += take;
                *used += take;
                drop(held);
                drop(used);
                inner.changed.notify_all();
                return take;
            }
            drop(held);
            used = inner.changed.wait(used).expect("staging budget");
        }
    }

    pub fn release(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let inner = &self.budget.inner;
        let mut used = inner.used.lock().expect("staging budget");
        let mut held = self.held.lock().expect("client staging");
        let take = bytes.min(*held);
        *held -= take;
        *used -= take;
        drop(held);
        drop(used);
        inner.changed.notify_all();
    }
}

impl Drop for ClientStaging {
    fn drop(&mut self) {
        let held = *self.held.lock().expect("client staging");
        self.release(held);
    }
}
