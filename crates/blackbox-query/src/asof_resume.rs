//! Resume a backward ASOF join across independently paged streams.

use crate::asof::{backward, AsofRow};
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

    /// Join the next measured page with newly arrived reference samples.
    ///
    /// Pages may end at different timestamps. Unread reference samples stay
    /// pending. Earlier reference samples are not scanned again. The last
    /// admissible reference is kept and emitted only while it is eligible.
    /// A page without measured samples only adds its reference samples to the
    /// pending list.
    pub fn push(&mut self, left: &[Sample], right: &[Sample]) -> Vec<AsofRow> {
        self.pending.extend_from_slice(right);
        let carried = usize::from(self.last.is_some());
        let mut window = Vec::with_capacity(self.pending.len() + 1);
        window.extend(self.last);
        window.append(&mut self.pending);
        let rows = backward(left, &window, self.max_age_ns);
        let limit = left.last().map(|sample| sample.t_ns);
        let mut index = carried;
        while index < window.len() && limit.is_some_and(|t_ns| window[index].t_ns <= t_ns) {
            self.last = Some(window[index]);
            index += 1;
        }
        self.pending = window[index..].to_vec();
        rows
    }
}
