use crate::{
    budget::{Budget, BudgetError, Reservation},
    head::HeadError,
};
use blackbox_wal::{AppendIo, Sample, SeriesId, WalAppender};
use std::{mem::size_of, sync::Arc};

#[derive(Default)]
pub(crate) struct SeriesBuffer {
    pub(crate) samples: Vec<Sample>,
    reservation: Option<Reservation>,
}

impl SeriesBuffer {
    pub(crate) fn compact(&mut self) {
        if let Some(reservation) = &mut self.reservation {
            let capacity = self.samples.capacity();
            self.samples.shrink_to_fit();
            reservation.release((capacity - self.samples.capacity()) * size_of::<Sample>());
        }
    }

    pub(crate) fn append<B: AppendIo + ?Sized>(
        buffer: &mut Arc<Self>,
        budget: &Budget,
        capacity: usize,
        wal: &mut WalAppender<'_, B>,
        series: SeriesId,
        sample: Sample,
    ) -> Result<(), HeadError> {
        if let Some(unique) = Arc::get_mut(buffer) {
            if unique.samples.len() < unique.samples.capacity() {
                wal.append(series, sample).map_err(HeadError::Wal)?;
                unique.samples.push(sample);
                return Ok(());
            }
        }
        let mut next = Self::allocate(budget, capacity, &buffer.samples)?;
        next.samples.push(sample);
        let next = Arc::new(next);
        wal.append(series, sample).map_err(HeadError::Wal)?;
        *buffer = next;
        Ok(())
    }

    fn allocate(budget: &Budget, capacity: usize, previous: &[Sample]) -> Result<Self, HeadError> {
        let bytes = capacity
            .checked_mul(size_of::<Sample>())
            .ok_or(HeadError::Budget(BudgetError::SizeOverflow))?;
        let reservation = budget.reserve(bytes).map_err(HeadError::Budget)?;
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(capacity)
            .map_err(|_| HeadError::AllocationFailed)?;
        if samples.capacity() != capacity {
            return Err(HeadError::AllocationFailed);
        }
        samples.extend_from_slice(previous);
        Ok(Self {
            samples,
            reservation: Some(reservation),
        })
    }
}
