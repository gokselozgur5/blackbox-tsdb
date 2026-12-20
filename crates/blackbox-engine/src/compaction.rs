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

/// Outcome of planning a rewrite under an explicit output budget.
#[derive(Debug, PartialEq, Eq)]
pub enum OutputCompaction<'a> {
    Rewrite(CompactionPlan<'a>),
    Deferred(CompactionDeferral),
}

/// Why a compaction rewrite was not started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionDeferral {
    OutputBudget,
    NoCandidate,
}

impl fmt::Display for CompactionDeferral {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutputBudget => f.write_str("replacement exceeds the output budget"),
            Self::NoCandidate => f.write_str("no complete overlapping group is available"),
        }
    }
}

/// Choose the earliest complete overlapping group that fits the input byte limit.
///
/// The caller supplies a consistent inventory of published files, including
/// reserved files. Within the two adjacent levels, any chain of overlapping
/// inclusive spans forms one group. A candidate must include both levels
/// and is skipped if any member is reserved or the whole group exceeds the
/// limit. Inputs are ordered by minimum timestamp, then by path.
///
/// Planning performs no I/O or reservations. Revalidate the inventory and
/// reserve the chosen files together before acting on the plan.
///
/// ```compile_fail
/// use blackbox_engine::{compaction::plan_compaction, head::Head};
///
/// fn plan_with_active_head(head: Head) {
///     let _ = plan_compaction(&[head], 0, 100);
/// }
/// ```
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

/// Plan a rewrite only when the replacement fits the temporary output budget.
///
/// Input selection reuses [plan_compaction] with no extra input-byte cap.
/// `output_bytes` is the caller-known replacement length. When that length
/// exceeds `max_output_bytes`, or no complete group exists, the result is a
/// deferral and the inventory is left unchanged.
pub fn plan_compaction_output<'a>(
    inventory: &[LevelSegment<'a>],
    source_level: u32,
    output_bytes: u64,
    max_output_bytes: u64,
) -> Result<OutputCompaction<'a>, CompactionError<'a>> {
    let Some(plan) = plan_compaction(inventory, source_level, u64::MAX)? else {
        return Ok(OutputCompaction::Deferred(CompactionDeferral::NoCandidate));
    };
    if output_bytes > max_output_bytes {
        return Ok(OutputCompaction::Deferred(CompactionDeferral::OutputBudget));
    }
    Ok(OutputCompaction::Rewrite(plan))
}

/// A compaction could not publish a replay-equivalent replacement.
#[derive(Debug)]
pub enum PublishCompactionError {
    Poisoned,
    StaleSnapshot,
    InvalidPlan,
    ReplayMismatch,
    OutputBudget,
    InvalidSegment(blackbox_segment::footer::SegmentError),
    Storage(crate::seal::SealError),
}

impl fmt::Display for PublishCompactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Poisoned => f.write_str("engine lock poisoned"),
            Self::StaleSnapshot => f.write_str("sealed generation changed since planning"),
            Self::InvalidPlan => f.write_str("plan does not match the current closed input group"),
            Self::ReplayMismatch => f.write_str("replacement would change sample replay"),
            Self::OutputBudget => f.write_str("replacement exceeds the output budget"),
            Self::InvalidSegment(error) => write!(f, "invalid segment: {error}"),
            Self::Storage(error) => write!(f, "compaction publication failed: {error}"),
        }
    }
}

impl std::error::Error for PublishCompactionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidSegment(error) => Some(error),
            Self::Storage(error) => Some(error),
            _ => None,
        }
    }
}
