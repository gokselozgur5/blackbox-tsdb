use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
};

const SERIES: u32 = 3;

fn encode_entry(block: &[(i64, f64)], offset: u32) -> (DirectoryEntry, Vec<u8>) {
    let series_id = BlockSeries(SERIES);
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
fn encodes_revalidate_fixture_blocks() {
    let (entry, encoded) = encode_entry(&[(2, 1.0), (2, 3.0)], 32);
    assert_eq!(entry.sample_count, 2);
    assert_eq!(entry.min_t_ns, 2);
    assert_eq!(entry.offset, 32);
    assert_eq!(entry.len, encoded.len() as u32);
}
