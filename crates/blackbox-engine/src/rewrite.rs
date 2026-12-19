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
