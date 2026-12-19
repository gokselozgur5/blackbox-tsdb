use std::collections::BTreeSet;

use blackbox_index::PostingList;
use blackbox_wal::SeriesId;

#[test]
fn sparse_and_dense_insertions_match_an_ordered_set() {
    let mut postings = PostingList::new();
    let mut expected = BTreeSet::new();
    // Fill one container with gaps, leaving the other containers sparse.
    let dense = (0..5000).rev().map(|offset| 65_536 + offset * 13);
    let sparse = [u32::MAX, 65_535, 64, 63, 0];
    for id in sparse
        .into_iter()
        .chain(dense)
        .chain([65_536, 0, u32::MAX, 65_549])
        .map(SeriesId)
    {
        assert_eq!(postings.insert(id), expected.insert(id), "{id:?}");
    }
    assert!(postings.iter().eq(expected.iter().copied()));

    assert!(!postings.remove(SeriesId(65_537)));
    // Remove enough members to return to sparse storage, then grow again.
    for offset in (0..5000).step_by(5) {
        for member in offset..offset + 4 {
            let id = SeriesId(65_536 + member * 13);
            assert_eq!(postings.remove(id), expected.remove(&id), "{id:?}");
            assert!(!postings.remove(id));
        }
    }
    assert!(postings.iter().eq(expected.iter().copied()));

    for id in (0..5000).map(|offset| SeriesId(65_536 + offset * 13)) {
        assert_eq!(postings.insert(id), expected.insert(id), "{id:?}");
    }
    assert!(postings.iter().eq(expected.iter().copied()));
}

#[test]
fn boundary_members_can_be_removed_until_the_list_is_empty() {
    let mut postings = PostingList::new();
    let left = SeriesId(65_535);
    let right = SeriesId(65_536);
    let last = SeriesId(u32::MAX);
    assert!(postings.is_empty());
    assert!(!postings.remove(last));

    for id in [last, right, left] {
        assert!(postings.insert(id));
    }
    assert!(postings.iter().eq([left, right, last]));

    assert!(postings.remove(right));
    assert!(!postings.remove(right));
    assert!(postings.iter().eq([left, last]));
    assert!(postings.remove(left));
    assert!(postings.remove(last));
    assert!(postings.is_empty());
    assert_eq!(postings.iter().next(), None);

    assert!(postings.insert(right));
    assert!(postings.iter().eq([right]));
}
