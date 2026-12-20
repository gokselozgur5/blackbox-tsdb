use std::collections::BTreeSet;

use blackbox_index::PostingList;
use blackbox_wal::SeriesId;

fn mixed_postings() -> (PostingList, BTreeSet<SeriesId>) {
    let mut postings = PostingList::new();
    let mut expected = BTreeSet::new();
    let dense = (0..5000).map(|offset| 65_536 + offset * 13);
    let sparse = [u32::MAX, 65_535, 64, 63, 0];
    for id in sparse.into_iter().chain(dense).map(SeriesId) {
        postings.insert(id);
        expected.insert(id);
    }
    (postings, expected)
}

#[test]
fn seek_suffix_matches_sorted_set_in_sparse_and_dense_containers() {
    let (postings, expected) = mixed_postings();
    for start in [0, 63, 64, 65_535, 65_536, 65_549, 65_550, 130_000, u32::MAX] {
        let start = SeriesId(start);
        let suffix: Vec<_> = expected.range(start..).copied().collect();
        assert!(postings.seek(start).eq(suffix), "{start:?}");
    }
}

#[test]
fn seek_allows_absent_start_and_stops_beyond_last_container() {
    let (postings, expected) = mixed_postings();
    let absent = SeriesId(1);
    assert!(!expected.contains(&absent));
    assert!(postings.seek(absent).eq(expected.range(absent..).copied()));

    let mut bounded = PostingList::new();
    bounded.insert(SeriesId(10));
    bounded.insert(SeriesId(65_541));
    assert!(bounded.seek(SeriesId(11)).eq([SeriesId(65_541)]));
    assert_eq!(bounded.seek(SeriesId(65_542)).next(), None);
    assert_eq!(bounded.seek(SeriesId(200_000)).next(), None);
    assert_eq!(PostingList::new().seek(SeriesId(0)).next(), None);
}
