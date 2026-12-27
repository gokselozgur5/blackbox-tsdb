//! Splitting one series into blocks bounded by encoded size and sample count.

use crate::blocks::{encode_block, BlockError, Sample, SeriesId};

/// Encode time-ordered `samples` into consecutive blocks of at most
/// `sample_limit` samples.
///
/// Empty input returns no blocks; a zero limit with nonempty input returns
/// [`BlockError::EmptyBlock`].
pub fn split_by_budget(
    series_id: SeriesId,
    mut samples: &[Sample],
    sample_limit: usize,
) -> Result<Vec<Vec<u8>>, BlockError> {
    let mut blocks = Vec::new();
    while !samples.is_empty() {
        let (block, count) = next_block(series_id, samples, sample_limit)?;
        blocks
            .try_reserve(1)
            .map_err(|_| BlockError::AllocationFailed)?;
        blocks.push(block);
        samples = &samples[count..];
    }
    Ok(blocks)
}

/// Return the first block of nonempty `samples` and the number it holds.
fn next_block(
    series_id: SeriesId,
    samples: &[Sample],
    sample_limit: usize,
) -> Result<(Vec<u8>, usize), BlockError> {
    let count = sample_limit.min(samples.len());
    Ok((encode_block(series_id, &samples[..count])?, count))
}
