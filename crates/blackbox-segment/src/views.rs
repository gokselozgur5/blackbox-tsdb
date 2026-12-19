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

/// A borrowed segment with checked framing and directory metadata.
///
/// The directory checksum protects the metadata used for pruning. Block
/// payloads are unchecked at open. Use [`SegmentView::open`] for full validation.
#[derive(Debug)]
pub struct IndexedSegmentView<'a> {
    pub(crate) image: &'a [u8],
    pub(crate) directory: crate::directory::BlockDirectory,
}

impl<'a> IndexedSegmentView<'a> {
    /// Check the segment framing and directory without reading block bytes.
    pub fn open(image: &'a [u8]) -> Result<Self, SegmentError> {
        let header = crate::footer::SegmentHeader::parse(image)?;
        let directory = crate::footer::read_directory(image, header.block_count)?;
        if header.block_count != 0 {
            let bounds = directory
                .entries()
                .iter()
                .fold((i64::MAX, i64::MIN), |(min, max), entry| {
                    (min.min(entry.min_t_ns), max.max(entry.max_t_ns))
                });
            if bounds != (header.min_t_ns, header.max_t_ns) {
                return Err(SegmentError::SegmentTimeBoundsMismatch);
            }
        }
        Ok(Self { image, directory })
    }
}
