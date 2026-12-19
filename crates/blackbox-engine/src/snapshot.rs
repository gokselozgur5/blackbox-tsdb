use crate::head::Head;
use blackbox_wal::{Sample, SeriesId};
use std::sync::Arc;

/// A pinned view of acknowledged samples at one instant.
#[derive(Clone)]
pub struct Snapshot {
    pub(crate) head: Arc<Head>,
}

impl Snapshot {
    /// Read samples for one series in acknowledgment order.
    pub fn samples(&self, series: SeriesId) -> Vec<Sample> {
        self.head.samples(series).to_vec()
    }
}
