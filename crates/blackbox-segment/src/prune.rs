use crate::{
    blocks::SeriesId,
    directory::{BlockDirectory, DirectoryEntry},
};

/// A query that could not be evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PruneError {
    ReversedBounds { start_ns: i64, end_ns: i64 },
    AllocationFailed,
}

impl std::fmt::Display for PruneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::ReversedBounds { start_ns, end_ns } => {
                write!(f, "query start {start_ns} exceeds end {end_ns}")
            }
            Self::AllocationFailed => f.write_str("could not allocate the selected blocks"),
        }
    }
}

impl std::error::Error for PruneError {}

/// Select blocks for one series in ascending physical offset order.
///
/// Both query endpoints are inclusive. Reversed bounds return an error.
pub fn prune(
    directory: &BlockDirectory,
    series_id: SeriesId,
    start_ns: i64,
    end_ns: i64,
) -> Result<Vec<&DirectoryEntry>, PruneError> {
    if start_ns > end_ns {
        return Err(PruneError::ReversedBounds { start_ns, end_ns });
    }

    let mut selected = Vec::new();
    for entry in directory.select(series_id, start_ns, end_ns) {
        selected
            .try_reserve(1)
            .map_err(|_| PruneError::AllocationFailed)?;
        selected.push(entry);
    }
    selected.sort_unstable_by_key(|entry| entry.offset);
    Ok(selected)
}
