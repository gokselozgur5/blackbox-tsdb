use std::{fmt, path::Path};

/// Metadata for one published, immutable segment supplied by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SealedSegment<'a> {
    /// Unique path to the published segment.
    pub path: &'a Path,
    /// Latest sample timestamp in the segment.
    pub max_t_ns: i64,
    /// Total length of the sealed file.
    pub size_bytes: u64,
}

/// Independent limits on sealed files. An absent limit disables that policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub max_age_ns: Option<u64>,
    pub max_bytes: Option<u64>,
}

/// Whole files to evict in oldest-first order and the resulting sealed size.
#[derive(Debug, PartialEq, Eq)]
pub struct RetentionPlan<'a> {
    pub evict: Vec<SealedSegment<'a>>,
    pub retained_bytes: u64,
}

/// The planner could not produce a plan from the supplied inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetentionError {
    DuplicatePath,
    SizeOverflow,
}

impl fmt::Display for RetentionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicatePath => f.write_str("sealed inventory contains a duplicate path"),
            Self::SizeOverflow => f.write_str("sealed byte total exceeds u64"),
        }
    }
}

impl std::error::Error for RetentionError {}
