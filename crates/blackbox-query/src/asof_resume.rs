//! Resume a backward ASOF join across paged streams, where the reference
//! pages must not lag behind the measured pages.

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
    /// Returns one row for every sample of `left` at once. The rows of all
    /// calls equal [`backward`] over the whole input if the caller keeps to
    /// these rules, which are not checked:
    ///
    /// - Timestamps of each stream do not decrease, within a call and from one
    ///   call to the next, as for [`backward`].
    /// - Each call holds, in `right` or from an earlier call, every reference
    ///   sample at or before its last measured timestamp, equal timestamps
    ///   included.
    ///
    /// The reference page may end later than the measured page. Reference
    /// samples after the last measured timestamp stay pending.
    ///
    /// A reference sample that arrives later is not matched to measured samples
    /// that were already returned, so the rows can then differ from
    /// [`backward`]. It still serves later measured samples.
    ///
    /// Earlier reference samples are not scanned again. The last admissible
    /// reference is kept and emitted only while it is eligible. A page without
    /// measured samples only adds its reference samples to the pending list.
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
