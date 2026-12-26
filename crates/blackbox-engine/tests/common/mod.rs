//! Segment image builder shared by the engine tests.

use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
};
use blackbox_wal::crc32c;

pub fn encode_entry(series: u32, block: &[(i64, f64)], offset: u32) -> (DirectoryEntry, Vec<u8>) {
    let series_id = BlockSeries(series);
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

pub fn image(blocks: &[(u32, &[(i64, f64)])]) -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    let times = || {
        blocks
            .iter()
            .flat_map(|(_, block)| block.iter().map(|pair| pair.0))
    };
    bytes.extend(times().min().unwrap().to_le_bytes());
    bytes.extend(times().max().unwrap().to_le_bytes());
    bytes.extend((blocks.len() as u32).to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let mut index = Vec::new();
    for &(series, block) in blocks {
        let (entry, encoded) = encode_entry(series, block, bytes.len() as u32);
        index.extend(entry.to_bytes());
        bytes.extend(encoded);
    }
    let offset = bytes.len() as u64;
    bytes.extend(&index);
    bytes.extend(offset.to_le_bytes());
    bytes.extend(crc32c(&index).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}
