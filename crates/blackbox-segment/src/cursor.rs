//! Sample scans over indexed compressed blocks.

use crate::{
    blocks::{
        materialize_sample, read_sample, read_timestamp, sample_decoders, timestamp_decoder,
        visit_samples, BlockError, Sample, SeriesId,
    },
    directory::DirectoryEntry,
    footer::{block_bytes, validate_entry, SegmentError},
    prune::PruneError,
    views::IndexedSegmentView,
};

/// A merged item, ordered by its timestamp.
trait Timed {
    fn t_ns(&self) -> i64;
}

impl Timed for Sample {
    fn t_ns(&self) -> i64 {
        self.t_ns
    }
}

impl Timed for i64 {
    fn t_ns(&self) -> i64 {
        *self
    }
}

/// One open block of a merge.
struct Run<T, I> {
    /// Next unyielded item, or `None` until the block is read again.
    head: Option<T>,
    /// Directory position, which orders equal timestamps.
    key: (i64, u32),
    samples: I,
}

/// Merge `blocks` by time, opening each one only when it can supply the next item.
///
/// `blocks` and the items of each opened block must follow the scan direction.
/// Runs that are not open together share one inline slot, so only overlapping
/// blocks need heap space here.
fn merge<'e, T: Timed, I: Iterator<Item = Result<T, SegmentError>>>(
    blocks: impl Iterator<Item = &'e DirectoryEntry>,
    descending: bool,
    mut open: impl FnMut(&'e DirectoryEntry) -> Result<I, SegmentError>,
) -> impl Iterator<Item = Result<T, SegmentError>> {
    let precedes = move |a: (i64, (i64, u32)), b: (i64, (i64, u32))| {
        if descending {
            a > b
        } else {
            a < b
        }
    };
    // Order of the first item an unopened block can hold.
    let bound = move |entry: &DirectoryEntry| {
        let t_ns = if descending {
            entry.max_t_ns
        } else {
            entry.min_t_ns
        };
        (t_ns, (entry.min_t_ns, entry.offset))
    };
    let earlier = move |a: Option<_>, b| Some(a.filter(|&a| !precedes(b, a)).unwrap_or(b));
    let mut blocks = blocks.peekable();
    let mut lead: Option<Run<T, I>> = None;
    let mut rest: Vec<Run<T, I>> = Vec::new();
    // Items of `lead` that precede this need no other block. `None` allows all.
    let mut limit = None;
    std::iter::from_fn(move || loop {
        if let Some(run) = lead.as_mut().filter(|run| run.head.is_none()) {
            match run.samples.next() {
                Some(Ok(item)) => {
                    let next = (item.t_ns(), run.key);
                    if limit.is_none_or(|limit| precedes(next, limit)) {
                        return Some(Ok(item));
                    }
                    run.head = Some(item);
                }
                Some(Err(error)) => return Some(Err(error)),
                None => lead = None,
            }
        }
        if lead.is_none() {
            lead = rest.pop();
        }
        // Every run in `rest` holds a head, and so does `lead` by now.
        let order = |run: &Run<T, I>| (run.head.as_ref().map_or(0, Timed::t_ns), run.key);
        // Smallest head left in `rest`, or largest when descending.
        let mut least = None;
        if let Some(run) = lead.as_mut() {
            for other in &mut rest {
                if precedes(order(other), order(run)) {
                    std::mem::swap(other, run);
                }
                least = earlier(least, order(other));
            }
        }
        let due = blocks.next_if(|entry| {
            lead.as_ref()
                .is_none_or(|run| precedes(bound(entry), order(run)))
        });
        if let Some(entry) = due {
            match open(entry) {
                Ok(samples) => {
                    let run = Run {
                        head: None,
                        key: (entry.min_t_ns, entry.offset),
                        samples,
                    };
                    if let Some(old) = lead.replace(run) {
                        least = earlier(least, order(&old));
                        rest.push(old);
                    }
                }
                Err(error) => return Some(Err(error)),
            }
        }
        // The open blocks may have changed, so find the limit again.
        limit = blocks
            .peek()
            .map_or(least, |entry| earlier(least, bound(entry)));
        if due.is_none() {
            return lead.as_mut()?.head.take().map(Ok);
        }
    })
}

/// Entries listed by one pass over a directory that is not in reverse scan order.
const ENTRY_BATCH: usize = 64;

/// Yield `entries` by descending maximum, then by reverse directory order.
///
/// Each pass lists the next `ENTRY_BATCH` entries, so heap use does not grow
/// with the number of entries.
fn by_descending_maximum<'e>(
    entries: impl Iterator<Item = &'e DirectoryEntry> + Clone,
) -> impl Iterator<Item = &'e DirectoryEntry> {
    let key = |entry: &DirectoryEntry| (entry.max_t_ns, entry.min_t_ns, entry.offset);
    let mut last = None;
    std::iter::from_fn(move || {
        // Kept in ascending order and yielded from the end.
        let mut batch: Vec<&DirectoryEntry> = Vec::with_capacity(ENTRY_BATCH);
        for entry in entries.clone() {
            if last.is_some_and(|last| key(entry) >= last) {
                continue;
            }
            if batch.len() == ENTRY_BATCH {
                if key(entry) < key(batch[0]) {
                    continue;
                }
                batch.remove(0);
            }
            batch.insert(batch.partition_point(|&kept| key(kept) < key(entry)), entry);
        }
        last = Some(key(batch.first()?));
        Some(batch.into_iter().rev())
    })
    .flatten()
}

impl IndexedSegmentView<'_> {
    /// Yield matching samples in time order, preserving duplicates.
    ///
    /// Both endpoints are inclusive. Equal timestamps keep directory order.
    /// Overlapping blocks are merged, and only blocks that overlap are open at
    /// once. Each selected block is validated before yielding samples from it.
    /// A bad block yields one error and scanning can continue with the others.
    pub fn scan_series(
        &self,
        series_id: SeriesId,
        start_ns: i64,
        end_ns: i64,
    ) -> Result<impl Iterator<Item = Result<Sample, SegmentError>> + '_, PruneError> {
        if start_ns > end_ns {
            return Err(PruneError::ReversedBounds { start_ns, end_ns });
        }
        let entries = self.directory.select(series_id, start_ns, end_ns);
        Ok(merge(entries, false, move |entry| {
            let bytes = block_bytes(self.image, entry);
            let block_error = move |error| SegmentError::Block {
                offset: entry.offset,
                error,
            };
            let (header, _) = validate_entry(entry, bytes)?;
            let (mut times, mut values) = sample_decoders(header, bytes).map_err(block_error)?;
            Ok((0..entry.sample_count)
                .map(move |_| read_sample(&mut times, &mut values).map_err(block_error))
                .take_while(move |item| !matches!(item, Ok(sample) if sample.t_ns > end_ns))
                .filter(move |item| !matches!(item, Ok(sample) if sample.t_ns < start_ns)))
        }))
    }

    /// Yield the samples of [`Self::scan_series`] in exactly the reverse order.
    ///
    /// Only overlapping blocks are held decoded at once. A bad block yields one
    /// error when the scan reaches it and scanning continues, so with overlaps
    /// the error is not at the mirrored position. If a later block of the series
    /// ends before an earlier one, the directory is read again for every
    /// `ENTRY_BATCH` blocks, listing at most that many entries at a time.
    pub fn scan_series_reverse(
        &self,
        series_id: SeriesId,
        start_ns: i64,
        end_ns: i64,
    ) -> Result<impl Iterator<Item = Result<Sample, SegmentError>> + '_, PruneError> {
        if start_ns > end_ns {
            return Err(PruneError::ReversedBounds { start_ns, end_ns });
        }
        let entries = self.directory.entries();
        let end = entries.partition_point(|e| (e.series_id, e.min_t_ns) <= (series_id, end_ns));
        let selected = entries[..end]
            .iter()
            .rev()
            .take_while(move |entry| entry.series_id == series_id)
            .filter(move |entry| entry.max_t_ns >= start_ns);
        // The merge takes blocks by descending maximum, which directory order
        // already gives unless one block's range ends inside an earlier one.
        let in_order = selected
            .clone()
            .is_sorted_by(|a, b| a.max_t_ns >= b.max_t_ns);
        let rescan = (!in_order).then(|| by_descending_maximum(selected.clone()));
        let blocks = in_order.then_some(selected).into_iter().flatten();
        Ok(merge(
            blocks.chain(rescan.into_iter().flatten()),
            true,
            move |entry| {
                let samples = self.decode_range(entry, start_ns, end_ns)?;
                Ok(samples.into_iter().rev().map(Ok))
            },
        ))
    }

    /// Yield the in-range samples of each selected block in directory order.
    ///
    /// Both endpoints are inclusive. Each block is decoded once. Overlapping
    /// blocks are not merged. A bad block yields one error and the remaining
    /// blocks can still be read.
    pub fn scan_series_blocks(
        &self,
        series_id: SeriesId,
        start_ns: i64,
        end_ns: i64,
    ) -> Result<impl Iterator<Item = Result<Vec<Sample>, SegmentError>> + '_, PruneError> {
        if start_ns > end_ns {
            return Err(PruneError::ReversedBounds { start_ns, end_ns });
        }
        let entries = self.directory.select(series_id, start_ns, end_ns);
        Ok(entries.map(move |entry| self.decode_range(entry, start_ns, end_ns)))
    }

    /// Decode one block once, check it against its entry and keep the
    /// samples inside the inclusive range.
    ///
    /// The checks match `validate_block` and `validate_entry`. `decode_block`
    /// is not used because its buffer grows past the block's sample count.
    fn decode_range(
        &self,
        entry: &DirectoryEntry,
        start_ns: i64,
        end_ns: i64,
    ) -> Result<Vec<Sample>, SegmentError> {
        let bytes = block_bytes(self.image, entry);
        let block_error = |error| SegmentError::Block {
            offset: entry.offset,
            error,
        };
        let mut samples = Vec::new();
        // Each sample uses at least one bit in both streams, so a wrong entry
        // count cannot reserve more than the block could hold.
        let capacity = entry.sample_count.min(entry.len.saturating_mul(4));
        samples
            .try_reserve_exact(capacity as usize)
            .map_err(|_| block_error(BlockError::AllocationFailed))?;
        let (mut first, mut last) = (None, 0);
        let header = visit_samples(bytes, |t_ns, bits| {
            first.get_or_insert(t_ns);
            last = t_ns;
            if (start_ns..=end_ns).contains(&t_ns) {
                samples
                    .try_reserve(1)
                    .map_err(|_| BlockError::AllocationFailed)?;
                samples.push(materialize_sample(t_ns, bits));
            }
            Ok(())
        })
        .map_err(block_error)?;
        if header.series_id != entry.series_id
            || header.sample_count != entry.sample_count
            || first.map(|first| (first, last)) != Some((entry.min_t_ns, entry.max_t_ns))
        {
            return Err(SegmentError::BlockMetadataMismatch {
                offset: entry.offset,
            });
        }
        Ok(samples)
    }

    /// Yield matching timestamps in time order, preserving duplicates.
    ///
    /// Both endpoints are inclusive. Blocks are merged as in
    /// [`Self::scan_series`], without decoding values. Each selected block is validated before
    /// yielding timestamps, including its checksum and encoded value stream.
    /// A bad block yields one error and scanning can continue with the others.
    pub fn scan_series_timestamps(
        &self,
        series_id: SeriesId,
        start_ns: i64,
        end_ns: i64,
    ) -> Result<impl Iterator<Item = Result<i64, SegmentError>> + '_, PruneError> {
        if start_ns > end_ns {
            return Err(PruneError::ReversedBounds { start_ns, end_ns });
        }

        let entries = self.directory.select(series_id, start_ns, end_ns);
        Ok(merge(entries, false, move |entry| {
            let bytes = block_bytes(self.image, entry);
            let block_error = move |error| SegmentError::Block {
                offset: entry.offset,
                error,
            };
            let (header, _) = validate_entry(entry, bytes)?;
            let mut times = timestamp_decoder(header, bytes).map_err(block_error)?;
            Ok((0..entry.sample_count)
                .map(move |_| read_timestamp(&mut times).map_err(block_error))
                .take_while(move |item| !matches!(item, Ok(t_ns) if *t_ns > end_ns))
                .filter(move |item| !matches!(item, Ok(t_ns) if *t_ns < start_ns)))
        }))
    }

    /// Yield at most `limit` items from an inclusive series scan.
    ///
    /// Errors count toward the limit. Once the limit is reached, the cursor
    /// does not read or validate any further blocks. A zero limit leaves all
    /// block payloads untouched, but reversed bounds still return an error.
    pub fn scan_series_limited(
        &self,
        series_id: SeriesId,
        start_ns: i64,
        end_ns: i64,
        limit: usize,
    ) -> Result<impl Iterator<Item = Result<Sample, SegmentError>> + '_, PruneError> {
        Ok(self.scan_series(series_id, start_ns, end_ns)?.take(limit))
    }

    /// Return the first sample at or after `target_ns`, if there is one.
    ///
    /// Blocks of one series may overlap, so every block that could hold an
    /// earlier match is validated and searched. A bad candidate is an error.
    /// Equal timestamps resolve to the first block in directory order.
    pub fn seek_series(
        &self,
        series_id: SeriesId,
        target_ns: i64,
    ) -> Result<Option<Sample>, SegmentError> {
        let mut best: Option<Sample> = None;
        for entry in self.directory.select(series_id, target_ns, i64::MAX) {
            // Entries are ordered by minimum, so no later block can improve.
            if best.is_some_and(|found| entry.min_t_ns >= found.t_ns) {
                break;
            }
            let bytes = block_bytes(self.image, entry);
            let (header, _) = validate_entry(entry, bytes)?;
            let block_error = |error| SegmentError::Block {
                offset: entry.offset,
                error,
            };
            let (mut times, mut values) = sample_decoders(header, bytes).map_err(block_error)?;
            for _ in 0..entry.sample_count {
                let sample = read_sample(&mut times, &mut values).map_err(block_error)?;
                if sample.t_ns >= target_ns {
                    if best.is_none_or(|found| sample.t_ns < found.t_ns) {
                        best = Some(sample);
                    }
                    break;
                }
            }
        }
        Ok(best)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::FLOAT_MATERIALIZATIONS;

    #[test]
    fn timestamp_projection_materializes_no_float_values() {
        let bytes = include_bytes!("../tests/fixtures/segv1-two-series.bin");
        let view = IndexedSegmentView::open(bytes).unwrap();
        let series_id = SeriesId(8);
        FLOAT_MATERIALIZATIONS.set(0);

        let sample = view
            .scan_series(series_id, -11, -11)
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(FLOAT_MATERIALIZATIONS.get(), 1);
        FLOAT_MATERIALIZATIONS.set(0);

        let projected = view
            .scan_series_timestamps(series_id, -11, -11)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(projected, [sample.t_ns]);
        assert_eq!(FLOAT_MATERIALIZATIONS.get(), 0);
    }
}
