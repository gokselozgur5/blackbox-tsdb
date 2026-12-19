use blackbox_segment::{
    blocks::decode_block,
    footer::{SegmentError, SegmentView},
};
use std::collections::BTreeMap;

pub(crate) type Samples = BTreeMap<u32, Vec<(i64, u64)>>;

pub(crate) fn read_samples(image: &[u8]) -> Result<Samples, SegmentError> {
    let view = SegmentView::open(image)?;
    let mut series = Samples::new();
    for (entry, bytes) in view.blocks() {
        let block = decode_block(bytes).map_err(|error| SegmentError::Block {
            offset: entry.offset,
            error,
        })?;
        series.entry(entry.series_id.0).or_default().extend(
            block
                .samples
                .into_iter()
                .map(|sample| (sample.t_ns, sample.value.to_bits())),
        );
    }
    Ok(series)
}

/// Find an insertion point that preserves every series in the original scan.
pub(crate) fn insertion_slot(segments: &[(Samples, bool)], output: &Samples) -> Option<usize> {
    let mut selected = Samples::new();
    for (samples, _) in segments.iter().filter(|(_, selected)| *selected) {
        for (&series, values) in samples {
            selected.entry(series).or_default().extend(values);
        }
    }
    if selected.is_empty() || &selected != output {
        return None;
    }
    let mut allowed = vec![true; segments.len() + 1];
    for (&series, inserted) in output {
        let mut original = Vec::new();
        let mut retained = Vec::new();
        let mut offsets = vec![0];
        for (samples, selected) in segments {
            if let Some(values) = samples.get(&series) {
                original.extend_from_slice(values);
                if !selected {
                    retained.extend_from_slice(values);
                }
            }
            offsets.push(retained.len());
        }
        let prefix = original
            .iter()
            .zip(&retained)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = original
            .iter()
            .rev()
            .zip(retained.iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let earliest = retained.len() - suffix;
        for (allowed, offset) in allowed.iter_mut().zip(offsets) {
            *allowed &= (earliest..=prefix).contains(&offset)
                && original[offset..offset + inserted.len()] == inserted[..];
        }
    }
    allowed.iter().position(|&allowed| allowed)
}
