use crate::retention::SealedSegment;

/// A published file in the compaction inventory.
///
/// Use one stable path per physical file, and include reserved files so their
/// spans can prevent overlapping compactions. Active heads are outside this
/// inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelSegment<'a> {
    pub sealed: SealedSegment<'a>,
    pub level: u32,
    pub min_t_ns: i64,
    pub reserved: bool,
}

impl LevelSegment<'_> {
    /// Whether this file intersects an inclusive timestamp span.
    pub fn overlaps(&self, min_t_ns: i64, max_t_ns: i64) -> bool {
        min_t_ns <= max_t_ns && self.min_t_ns <= max_t_ns && min_t_ns <= self.sealed.max_t_ns
    }
}

impl crate::snapshot::Snapshot {
    /// Return metadata for managed files in acknowledgment order.
    ///
    /// Generic seals and the active head are excluded. Execution must still
    /// check that this snapshot names the current sealed generation.
    pub fn levels(&self) -> Result<Vec<LevelSegment<'_>>, blackbox_segment::footer::SegmentError> {
        use blackbox_segment::footer::SegmentHeader;

        self.sealed
            .iter()
            .filter_map(|segment| {
                let path = segment.path.as_deref()?;
                Some(
                    SegmentHeader::parse(&segment.image).map(|header| LevelSegment {
                        sealed: SealedSegment {
                            path,
                            max_t_ns: header.max_t_ns,
                            size_bytes: segment.image.len() as u64,
                        },
                        level: segment.level,
                        min_t_ns: header.min_t_ns,
                        reserved: false,
                    }),
                )
            })
            .collect()
    }
}
