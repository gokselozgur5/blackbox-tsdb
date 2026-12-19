use crate::levels::LevelSegment;
use std::{fmt, path::Path};

/// A group of immutable files to merge into the destination level.
#[derive(Debug, PartialEq, Eq)]
pub struct CompactionPlan<'a> {
    pub destination_level: u32,
    pub inputs: Vec<LevelSegment<'a>>,
    pub total_bytes: u64,
}

/// Invalid metadata or level selection supplied to the planner.
#[derive(Debug, PartialEq, Eq)]
pub enum CompactionError<'a> {
    DuplicatePath(&'a Path),
    ReversedBounds(&'a Path),
    NoAdjacentLevel,
}

impl fmt::Display for CompactionError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicatePath(path) => write!(f, "duplicate segment path: {}", path.display()),
            Self::ReversedBounds(path) => write!(f, "reversed segment bounds: {}", path.display()),
            Self::NoAdjacentLevel => f.write_str("source level has no higher adjacent level"),
        }
    }
}

impl std::error::Error for CompactionError<'_> {}
