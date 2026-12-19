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

pub fn plan_compaction<'a>(
    inventory: &[LevelSegment<'a>],
    source_level: u32,
    max_bytes: u64,
) -> Result<Option<CompactionPlan<'a>>, CompactionError<'a>> {
    use CompactionError::NoAdjacentLevel;
    let target = source_level.checked_add(1).ok_or(NoAdjacentLevel)?;
    let mut paths = std::collections::HashSet::with_capacity(inventory.len());
    for segment in inventory {
        if !paths.insert(segment.sealed.path) {
            return Err(CompactionError::DuplicatePath(segment.sealed.path));
        }
        if segment.min_t_ns > segment.sealed.max_t_ns {
            return Err(CompactionError::ReversedBounds(segment.sealed.path));
        }
    }
    let mut ordered = inventory.to_vec();
    ordered.retain(|segment| segment.level == source_level || segment.level == target);
    ordered.sort_unstable_by_key(|segment| (segment.min_t_ns, segment.sealed.path));
    let mut remaining = ordered.as_slice();
    while let Some(first) = remaining.first() {
        let mut end = first.sealed.max_t_ns;
        let count = remaining
            .iter()
            .take_while(|segment| {
                let overlaps = segment.overlaps(first.min_t_ns, end);
                end = end.max(segment.sealed.max_t_ns);
                overlaps
            })
            .count();
        let (group, rest) = remaining.split_at(count);
        remaining = rest;
        if group.iter().any(|segment| segment.reserved)
            || !group.iter().any(|segment| segment.level != first.level)
        {
            continue;
        }
        if let Some(bytes_left) = group.iter().try_fold(max_bytes, |bytes, segment| {
            bytes.checked_sub(segment.sealed.size_bytes)
        }) {
            return Ok(Some(CompactionPlan {
                destination_level: target,
                inputs: group.to_vec(),
                total_bytes: max_bytes - bytes_left,
            }));
        }
    }
    Ok(None)
}
