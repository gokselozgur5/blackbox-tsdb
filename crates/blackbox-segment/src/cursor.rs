//! Sample scans over indexed compressed blocks.

use crate::{
    blocks::{read_sample, sample_decoders, Sample, SeriesId},
    footer::{block_bytes, validate_entry, SegmentError},
    prune::PruneError,
    views::IndexedSegmentView,
};

impl IndexedSegmentView<'_> {
    /// Yield matching samples in directory order, preserving duplicates.
    ///
    /// Both endpoints are inclusive. Each selected block is validated before
    /// yielding samples from it. A bad block yields one error and scanning
    /// can continue with the next block.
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
        Ok(entries.flat_map(move |entry| {
            let bytes = block_bytes(self.image, entry);
            let block_error = move |error| SegmentError::Block {
                offset: entry.offset,
                error,
            };
            let (decoders, error) = match validate_entry(entry, bytes)
                .and_then(|(header, _)| sample_decoders(header, bytes).map_err(block_error))
            {
                Ok(decoders) => (Some(decoders), None),
                Err(error) => (None, Some(error)),
            };
            let samples = decoders
                .into_iter()
                .flat_map(move |(mut times, mut values)| {
                    (0..entry.sample_count)
                        .map(move |_| read_sample(&mut times, &mut values).map_err(block_error))
                        .take_while(move |item| !matches!(item, Ok(sample) if sample.t_ns > end_ns))
                        .filter(move |item| !matches!(item, Ok(sample) if sample.t_ns < start_ns))
                });
            error.into_iter().map(Err).chain(samples)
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
}
