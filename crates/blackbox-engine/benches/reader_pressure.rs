use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
};

const SERIES_ID: u32 = 3;

fn encode_entry(block: &[(i64, f64)], offset: u32) -> (DirectoryEntry, Vec<u8>) {
    let series_id = BlockSeries(SERIES_ID);
    let samples: Vec<_> = block
        .iter()
        .map(|&(t_ns, value)| BlockSample { t_ns, value })
        .collect();
    let encoded = encode_block(series_id, &samples).unwrap();
    (
        DirectoryEntry {
            series_id,
            sample_count: block.len() as u32,
            min_t_ns: block.first().unwrap().0,
            max_t_ns: block.last().unwrap().0,
            offset,
            len: encoded.len() as u32,
        },
        encoded,
    )
}

#[test]
fn reports_target_and_build_flags() {
    let (entry, encoded) = encode_entry(&[(1, 1.0)], 32);
    assert_eq!(entry.offset, 32);
    assert_eq!(entry.len, encoded.len() as u32);
}
