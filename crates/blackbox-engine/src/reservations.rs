use crate::{
    budget::{Budget, BudgetError, Reservation},
    head::HeadError,
};
use blackbox_wal::Sample;
use std::mem::size_of;

#[derive(Default)]
pub(crate) struct SeriesBuffer {
    pub(crate) samples: Vec<Sample>,
    _reservation: Option<Reservation>,
}

impl SeriesBuffer {
    pub(crate) fn allocate(
        budget: &Budget,
        capacity: usize,
        previous: &[Sample],
    ) -> Result<Self, HeadError> {
        let bytes = capacity
            .checked_mul(size_of::<Sample>())
            .ok_or(HeadError::Budget(BudgetError::SizeOverflow))?;
        let reservation = budget.reserve(bytes).map_err(HeadError::Budget)?;
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(capacity)
            .map_err(|_| HeadError::AllocationFailed)?;
        samples.extend_from_slice(previous);
        Ok(Self {
            samples,
            _reservation: Some(reservation),
        })
    }
}
