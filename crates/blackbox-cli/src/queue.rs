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
    closed: Mutex<bool>,
}

impl FrameQueue {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            frames: Mutex::new(VecDeque::new()),
            changed: Condvar::new(),
            closed: Mutex::new(false),
        }
    }

    /// Marks the queue closed and wakes every waiter.
    ///
    /// The flag changes only while the `frames` lock is held, so a `push` or
    /// `pop` between its test of the flag and its wait cannot miss the change.
    pub fn close(&self) {
        let _frames = self.frames.lock().expect("ingest queue");
        *self.closed.lock().expect("ingest queue") = true;
        self.changed.notify_all();
    }

    pub fn len(&self) -> usize {
        self.frames.lock().expect("ingest queue").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn push(&self, sample: IngestSample) -> bool {
        let mut frames = self.frames.lock().expect("ingest queue");
        while frames.len() >= self.limit && !*self.closed.lock().expect("ingest queue") {
            frames = self.changed.wait(frames).expect("ingest queue");
        }
        if *self.closed.lock().expect("ingest queue") {
            return false;
        }
        frames.push_back(sample);
        self.changed.notify_all();
        true
    }

    pub fn pop(&self) -> Option<IngestSample> {
        let mut frames = self.frames.lock().expect("ingest queue");
        loop {
            if let Some(sample) = frames.pop_front() {
                self.changed.notify_all();
                return Some(sample);
            }
            if *self.closed.lock().expect("ingest queue") {
                return None;
            }
            frames = self.changed.wait(frames).expect("ingest queue");
        }
    }

    pub fn try_pop(&self) -> Option<Option<IngestSample>> {
        let mut frames = self.frames.lock().expect("ingest queue");
        if let Some(sample) = frames.pop_front() {
            self.changed.notify_all();
            return Some(Some(sample));
        }
        if *self.closed.lock().expect("ingest queue") {
            return Some(None);
        }
        None
    }

    /// Waits until the queue holds `target` frames or is closed.
    ///
    /// Returns `true` when the queue holds at least `target` frames, even if it
    /// is closed, and `false` when it is closed with fewer.
    pub fn wait_for_len(&self, target: usize) -> bool {
        let mut frames = self.frames.lock().expect("ingest queue");
        while frames.len() < target && !*self.closed.lock().expect("ingest queue") {
            frames = self.changed.wait(frames).expect("ingest queue");
        }
        frames.len() >= target
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn close_sets_the_flag_only_under_the_frames_lock() {
        let queue = Arc::new(FrameQueue::new(1));
        let frames = queue.frames.lock().expect("frames");
        let closer = {
            let queue = Arc::clone(&queue);
            thread::spawn(move || queue.close())
        };
        thread::sleep(Duration::from_millis(100));
        let closed_early = *queue.closed.lock().expect("closed");
        drop(frames);
        closer.join().expect("closer");

        assert!(!closed_early, "flag changed without the frames lock");
        assert!(*queue.closed.lock().expect("closed"));
        assert!(queue.pop().is_none());
    }

    #[test]
    fn wait_for_len_ends_when_the_queue_is_closed() {
        let queue = Arc::new(FrameQueue::new(2));
        let (done, result) = mpsc::channel();
        let waiter = Arc::clone(&queue);
        thread::spawn(move || {
            done.send(waiter.wait_for_len(1)).expect("result");
        });
        thread::sleep(Duration::from_millis(100));
        queue.close();

        let ended = result.recv_timeout(Duration::from_secs(5));
        assert_eq!(ended, Ok(false), "wait on an empty closed queue");

        let queue = FrameQueue::new(2);
        let sample = IngestSample {
            series: blackbox_wal::SeriesId(1),
            sample: blackbox_wal::Sample {
                t_ns: 0,
                value: 0.0,
            },
        };
        assert!(queue.push(sample));
        queue.close();
        assert!(queue.wait_for_len(1), "closed queue holds the target");
    }

    #[test]
    fn close_keeps_the_frames_lock_until_the_flag_is_set() {
        let queue = Arc::new(FrameQueue::new(1));
        let closed = queue.closed.lock().expect("closed");
        let closer = {
            let queue = Arc::clone(&queue);
            thread::spawn(move || queue.close())
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut held = false;
        while !held && Instant::now() < deadline {
            if queue.frames.try_lock().is_err() {
                // A second failure tells a kept lock from a passing one.
                thread::sleep(Duration::from_millis(50));
                held = queue.frames.try_lock().is_err();
            }
            thread::sleep(Duration::from_millis(1));
        }
        drop(closed);
        closer.join().expect("closer");

        assert!(held, "close let go of the frames lock before the flag");
        assert!(*queue.closed.lock().expect("closed"));
    }
}
