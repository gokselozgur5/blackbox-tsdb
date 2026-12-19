//! Checked views over caller-owned sealed segment bytes.

pub use crate::footer::{SegmentError, SegmentView};

use crate::{
    blocks::SeriesId,
    directory::DirectoryEntry,
    prune::{self, PruneError},
};

impl SegmentView<'_> {
    /// Select block metadata for one series in physical order.
    ///
    /// Both timestamps are inclusive. Reversed bounds return an error.
    pub fn prune(
        &self,
        series_id: SeriesId,
        start_ns: i64,
        end_ns: i64,
    ) -> Result<Vec<&DirectoryEntry>, PruneError> {
        prune::prune(self.directory(), series_id, start_ns, end_ns)
    }
}
