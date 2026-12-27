use super::Engine;
use crate::expire::ExpireError;

/// Image bytes of managed segments at one instant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PinReport {
    /// Expired or compacted segments that a snapshot still holds.
    pub pinned_bytes: u64,
    /// Expired or compacted segments that are released but not yet removed.
    pub eligible_bytes: u64,
    /// Published segments that are registered for retention.
    pub retained_bytes: u64,
}

impl Engine {
    /// Report how many retention bytes reader snapshots keep from cleanup.
    ///
    /// A file that was removed while its directory sync is still pending counts
    /// in neither `pinned_bytes` nor `eligible_bytes`. Segments published by
    /// `seal` are not counted.
    ///
    /// Waits for a running seal or cleanup, but not while a compaction writes
    /// its output file. Do not call it from the operation given to
    /// [`Self::retry_retired_with`] or from a storage callback.
    pub fn pin_report(&self) -> Result<PinReport, ExpireError> {
        let pending = self.writer.lock().map_err(|_| ExpireError::Poisoned)?;
        let state = self.state.lock().map_err(|_| ExpireError::Poisoned)?;
        let mut report = PinReport::default();
        for segment in pending.iter().filter(|segment| !segment.is_unlinked()) {
            if segment.is_pinned() {
                report.pinned_bytes += segment.size_bytes();
            } else {
                report.eligible_bytes += segment.size_bytes();
            }
        }
        report.retained_bytes = state
            .sealed
            .iter()
            .filter(|segment| segment.path.is_some())
            .map(|segment| segment.image.len() as u64)
            .sum();
        Ok(report)
    }
}
