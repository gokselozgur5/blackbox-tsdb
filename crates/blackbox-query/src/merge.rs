use blackbox_segment::blocks::{Sample, SeriesId};
use std::{cmp::Reverse, collections::BinaryHeap, iter};

/// A sample paired with its series identifier.
pub type MergedSample = (SeriesId, Sample);

/// Merge cursors whose samples have nondecreasing timestamps.
///
/// A segment scan can be passed directly when its directory order also gives
/// nondecreasing timestamps. Overlapping blocks can violate that requirement.
/// The caller is responsible for supplying ordered cursors.
///
/// Ties are ordered by series ID and then by input position. Each cursor's
/// order is preserved, with at most one sample per cursor in the heap.
/// Construction reads each cursor once in input order and returns the first error.
/// After yielding a sample, the next call refills its cursor before selecting
/// another sample. A refill error is yielded once and ends the merge.
pub fn merge<I, E>(
    inputs: impl IntoIterator<Item = (SeriesId, I)>,
) -> Result<impl Iterator<Item = Result<MergedSample, E>>, E>
where
    I: Iterator<Item = Result<Sample, E>>,
{
    let mut cursors = Vec::new();
    let mut heap = BinaryHeap::new();
    // The payload bits preserve every measurement. Source position breaks all
    // remaining heap ties because each source contributes at most one entry.
    let frontier = |series, source, sample: Sample| {
        Reverse((sample.t_ns, series, source, sample.value.to_bits()))
    };
    for (source, (series, mut cursor)) in inputs.into_iter().enumerate() {
        if let Some(sample) = cursor.next().transpose()? {
            heap.push(frontier(series, source, sample));
        }
        cursors.push(cursor);
    }
    let mut refill = None::<(SeriesId, usize)>;
    Ok(iter::from_fn(move || {
        if let Some((series, source)) = refill.take() {
            match cursors[source].next() {
                Some(Ok(sample)) => heap.push(frontier(series, source, sample)),
                Some(Err(error)) => {
                    heap.clear();
                    return Some(Err(error));
                }
                None => {}
            }
        }
        let Reverse((t_ns, series, source, bits)) = heap.pop()?;
        refill = Some((series, source));
        let value = f64::from_bits(bits);
        Some(Ok((series, Sample { t_ns, value })))
    }))
}
