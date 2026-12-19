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
