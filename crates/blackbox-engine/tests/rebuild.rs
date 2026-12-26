use blackbox_engine::head::{Head, HeadError};
use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
};
use blackbox_wal::crc32c;

/// Builds a segment holding one block for one series.
fn image(series: u32, t_ns: i64) -> Vec<u8> {
    let series_id = BlockSeries(series);
    let block = encode_block(series_id, &[BlockSample { t_ns, value: 1.0 }]).unwrap();
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend(t_ns.to_le_bytes());
    bytes.extend(t_ns.to_le_bytes());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let entry = DirectoryEntry {
        series_id,
        sample_count: 1,
        min_t_ns: t_ns,
        max_t_ns: t_ns,
        offset: bytes.len() as u32,
        len: block.len() as u32,
    };
    bytes.extend(block);
    let offset = bytes.len() as u64;
    let index = entry.to_bytes();
    bytes.extend(index);
    bytes.extend(offset.to_le_bytes());
    bytes.extend(crc32c(&index).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

#[test]
fn sealed_series_count_toward_the_series_limit() {
    let sealed = [image(1, 100), image(1, 40), image(2, 7)];
    assert!(Head::new(2, 4).restored(&sealed).is_ok());
    assert_eq!(
        Head::new(1, 4).restored(&sealed).err(),
        Some(blackbox_engine::head::RestoreError::Head(
            HeadError::TooManySeries
        ))
    );
}
