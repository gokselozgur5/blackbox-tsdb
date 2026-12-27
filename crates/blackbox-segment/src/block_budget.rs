//! Splitting one series into blocks bounded by encoded size and sample count.

use crate::blocks::{encode_block, BlockError, Sample, SeriesId};
use blackbox_codec::DeltaError;

/// Encode `samples`, which must be time-ordered, into consecutive blocks.
///
/// Each block holds the longest prefix of the remaining samples that has at
/// most `sample_limit` samples and encodes to at most `byte_budget` bytes.
/// A sample whose own block exceeds the budget is returned alone in that
/// oversized block, so no sample is dropped. Empty input returns no blocks;
/// a zero limit with nonempty input returns [`BlockError::EmptyBlock`].
///
/// A longer prefix that cannot be encoded because of a timestamp delta
/// overflow or a length overflow does not fit, so the series is split before
/// it. Other encoding errors are returned.
///
/// For a nonzero limit, a decreasing timestamp is always returned as
/// [`DeltaError::OutOfOrderTimestamp`], also across a block boundary.
///
/// The prefix length is found by doubling and then bisecting, so a block of
/// `n` samples costs `O(log n)` calls to [`encode_block`] over `O(n log n)`
/// samples in total.
pub fn split_by_budget(
    series_id: SeriesId,
    mut samples: &[Sample],
    byte_budget: usize,
    sample_limit: usize,
) -> Result<Vec<Vec<u8>>, BlockError> {
    let mut blocks = Vec::new();
    while !samples.is_empty() {
        let (block, count) = next_block(series_id, samples, byte_budget, sample_limit)?;
        // No probe saw the pair that straddles the boundary.
        if let Some(next) = samples.get(count) {
            if next.t_ns < samples[count - 1].t_ns {
                let unordered = DeltaError::OutOfOrderTimestamp;
                return Err(BlockError::TimestampEncode(unordered));
            }
        }
        blocks
            .try_reserve(1)
            .map_err(|_| BlockError::AllocationFailed)?;
        blocks.push(block);
        samples = &samples[count..];
    }
    Ok(blocks)
}

/// Return the first block of nonempty `samples` and the number it holds.
///
/// Appending a sample never shortens a block, so the fit test is monotonic.
fn next_block(
    series_id: SeriesId,
    samples: &[Sample],
    byte_budget: usize,
    sample_limit: usize,
) -> Result<(Vec<u8>, usize), BlockError> {
    let limit = sample_limit.min(samples.len());
    // This slice is empty for a zero limit, which reports `EmptyBlock`.
    let mut block = encode_block(series_id, &samples[..limit.min(1)])?;
    let mut count = 1;
    // The smallest count known not to fit, or one past the limit.
    let mut end = limit + 1;
    let mut doubling = true;
    while end - count > 1 {
        let probe = if doubling {
            count.saturating_mul(2).min(end - 1)
        } else {
            count + (end - count) / 2
        };
        match encode_block(series_id, &samples[..probe]) {
            Ok(candidate) if candidate.len() <= byte_budget => {
                (block, count) = (candidate, probe);
            }
            Ok(_)
            | Err(
                BlockError::PayloadLengthOverflow
                | BlockError::SampleCountOverflow
                | BlockError::TimestampEncode(DeltaError::ArithmeticOverflow),
            ) => (end, doubling) = (probe, false),
            Err(error) => return Err(error),
        }
    }
    Ok((block, count))
}
