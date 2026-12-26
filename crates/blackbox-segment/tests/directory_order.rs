use blackbox_segment::blocks::SeriesId;
use blackbox_segment::directory::{BlockDirectory, DirectoryEntry};

fn entry(series: u32, offset: u32) -> DirectoryEntry {
    DirectoryEntry {
        series_id: SeriesId(series),
        sample_count: 1,
        min_t_ns: 10,
        max_t_ns: 20,
        offset,
        len: 8,
    }
}

#[test]
fn every_input_permutation_yields_one_canonical_order() {
    // Series 2 sits first in the file so that offset order differs from series order.
    let other = entry(2, 32);
    let low = entry(1, 40);
    let high = entry(1, 48);
    for input in [
        [low, high, other],
        [low, other, high],
        [high, low, other],
        [high, other, low],
        [other, low, high],
        [other, high, low],
    ] {
        let directory = BlockDirectory::new(input.to_vec(), 32..56).unwrap();
        assert_eq!(directory.entries(), &[low, high, other], "{input:?}");
        let selected: Vec<_> = directory
            .select(SeriesId(1), i64::MIN, i64::MAX)
            .copied()
            .collect();
        assert_eq!(selected, [low, high], "{input:?}");
    }
}
