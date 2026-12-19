use blackbox_segment::blocks::SeriesId;
use blackbox_segment::directory::{BlockDirectory, DirectoryEntry};

fn entry(series: u32, offset: u32, min_t_ns: i64, max_t_ns: i64) -> DirectoryEntry {
    DirectoryEntry {
        series_id: SeriesId(series),
        sample_count: 1,
        min_t_ns,
        max_t_ns,
        offset,
        len: 8,
    }
}

#[test]
fn selects_shared_timestamps_from_a_handcrafted_sparse_layout() {
    let bytes = [
        // Series 2 at timestamp 7, offset 80.
        2, 0, 0, 0, 1, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 80, 0, 0, 0, 8, 0,
        0, 0, // Series 1 through timestamp 7, offset 32.
        1, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0, 0, 8, 0,
        0, 0, // Series 1 from timestamp 12, adjacent to its earlier block.
        1, 0, 0, 0, 1, 0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0, 14, 0, 0, 0, 0, 0, 0, 0, 40, 0, 0, 0, 8, 0,
        0, 0,
    ];
    let directory = BlockDirectory::from_bytes(&bytes, 32..88).unwrap();
    let first = entry(1, 32, 3, 7);
    let second = entry(1, 40, 12, 14);
    let third = entry(2, 80, 7, 7);
    assert_eq!(directory.entries(), &[first, second, third]);
    assert_eq!(first.to_bytes().as_slice(), &bytes[32..64]);
    assert_eq!(directory.select(SeriesId(1), 7, 7).next(), Some(&first));
    assert_eq!(directory.select(SeriesId(2), 7, 7).next(), Some(&third));
    assert_eq!(directory.select(SeriesId(1), 8, 11).count(), 0);
    assert_eq!(directory.select(SeriesId(1), 7, 12).count(), 2);
    assert_eq!(directory.select(SeriesId(3), 7, 7).count(), 0);
}
