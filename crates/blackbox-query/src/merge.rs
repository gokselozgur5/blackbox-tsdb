use blackbox_segment::blocks::{Sample, SeriesId};
use std::{
    cmp::Reverse,
    collections::{BTreeSet, BinaryHeap},
    error, fmt, iter,
};

/// A sample paired with its series identifier.
pub type MergedSample = (SeriesId, Sample);

/// How far a merged replay has advanced through each of its inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Continuation {
    snapshot: u64,
    taken: Vec<(SeriesId, usize)>,
}

/// Why a merged replay could not be opened.
#[derive(Debug, PartialEq, Eq)]
pub enum ResumeError<E> {
    /// The continuation belongs to another snapshot number.
    Snapshot,
    /// The inputs differ in number or series, or one ends before its count.
    Inputs,
    /// A cursor failed while it was skipped or primed.
    Source(E),
}

/// Merge cursors whose samples have nondecreasing timestamps.
///
/// A forward `IndexedSegmentView::scan_series` cursor can be passed directly,
/// because it merges overlapping blocks into time order.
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
    merge_opened(inputs.into_iter().map(Ok)).map(without_positions)
}

/// Merge only cursors for the selected series, opening them in input order.
///
/// Each selected input is opened and primed before advancing to the next input.
/// Duplicate requested IDs have no effect. Multiple inputs for a selected ID
/// still contribute independently, with the ordering and errors of [`merge`].
pub fn merge_selected<I, E, F>(
    inputs: impl IntoIterator<Item = (SeriesId, F)>,
    selection: &[SeriesId],
) -> Result<impl Iterator<Item = Result<MergedSample, E>>, E>
where
    I: Iterator<Item = Result<Sample, E>>,
    F: FnOnce() -> Result<I, E>,
{
    let selection: BTreeSet<_> = selection.iter().copied().collect();
    let opened = inputs
        .into_iter()
        .filter(move |(series, _)| selection.contains(series))
        .map(|(series, open)| open().map(|cursor| (series, cursor)));
    merge_opened(opened).map(without_positions)
}

/// A merged replay that can report where it stopped.
pub struct Resumable<I> {
    merged: I,
    position: Continuation,
}

impl<I> Resumable<I> {
    /// The position after every sample returned so far.
    pub fn continuation(&self) -> Continuation {
        self.position.clone()
    }
}

impl<I, E> Iterator for Resumable<I>
where
    I: Iterator<Item = Result<(usize, MergedSample), E>>,
{
    type Item = Result<MergedSample, E>;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.merged.next()?;
        Some(item.map(|(source, sample)| {
            self.position.taken[source].1 += 1;
            sample
        }))
    }
}

fn without_positions<E>(
    merged: impl Iterator<Item = Result<(usize, MergedSample), E>>,
) -> impl Iterator<Item = Result<MergedSample, E>> {
    merged.map(|item| item.map(|(_, sample)| sample))
}

fn merge_opened<I, E>(
    inputs: impl IntoIterator<Item = Result<(SeriesId, I), E>>,
) -> Result<impl Iterator<Item = Result<(usize, MergedSample), E>>, E>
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
    for (source, input) in inputs.into_iter().enumerate() {
        let (series, mut cursor) = input?;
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
        Some(Ok((source, (series, Sample { t_ns, value }))))
    }))
}
