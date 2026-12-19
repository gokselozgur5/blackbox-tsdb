use std::{fmt, path::Path};

/// Metadata for one published, immutable segment supplied by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SealedSegment<'a> {
    /// Unique path to the published segment. Use one path per physical file.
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

/// Compute an eviction plan from a snapshot of published segment metadata.
///
/// Supply a nondecreasing watermark in the same time domain as the samples
/// across successive plans. Segments ending strictly before the age cutoff
/// are evicted first. The remaining files are evicted oldest first until
/// their total is at or below the byte limit. Equal timestamps are ordered
/// by ascending path. The total after age eviction must fit in a `u64`.
///
/// The active head cannot be passed as a candidate.
///
/// ```compile_fail
/// use blackbox_engine::{head::Head, retention::{plan_retention, RetentionPolicy}};
///
/// fn plan_with_active_head(head: Head) {
///     let _ = plan_retention(&[head], RetentionPolicy::default(), 0);
/// }
/// ```
pub fn plan_retention<'a>(
    segments: &[SealedSegment<'a>],
    policy: RetentionPolicy,
    watermark_ns: i64,
) -> Result<RetentionPlan<'a>, RetentionError> {
    let mut paths = std::collections::HashSet::with_capacity(segments.len());
    if segments.iter().any(|segment| !paths.insert(segment.path)) {
        return Err(RetentionError::DuplicatePath);
    }

    let mut ordered = segments.to_vec();
    ordered.sort_unstable_by_key(|segment| (segment.max_t_ns, segment.path));

    let cutoff = policy
        .max_age_ns
        .map(|age| i128::from(watermark_ns) - i128::from(age));
    let expired = ordered.partition_point(|segment| {
        cutoff.is_some_and(|cutoff| i128::from(segment.max_t_ns) < cutoff)
    });

    let mut retained_bytes = ordered[expired..]
        .iter()
        .try_fold(0u64, |total, segment| total.checked_add(segment.size_bytes))
        .ok_or(RetentionError::SizeOverflow)?;

    let mut evicted = expired;
    if let Some(limit) = policy.max_bytes {
        for segment in &ordered[expired..] {
            if retained_bytes <= limit {
                break;
            }
            retained_bytes -= segment.size_bytes;
            evicted += 1;
        }
    }
    ordered.truncate(evicted);
    Ok(RetentionPlan {
        evict: ordered,
        retained_bytes,
    })
}
