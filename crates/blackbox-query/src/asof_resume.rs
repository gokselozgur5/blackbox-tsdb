//! Resume a backward ASOF join across independently paged streams.

use blackbox_segment::blocks::Sample;

/// Continuation state for a paged backward join.
#[derive(Clone, Debug, PartialEq)]
pub struct AsofResume {
    last: Option<Sample>,
    pending: Vec<Sample>,
    max_age_ns: Option<i64>,
}

impl AsofResume {
    /// Start a join that keeps matches within `max_age_ns` when set.
    pub fn new(max_age_ns: Option<i64>) -> Self {
        Self {
            last: None,
            pending: Vec::new(),
            max_age_ns,
        }
    }
}
