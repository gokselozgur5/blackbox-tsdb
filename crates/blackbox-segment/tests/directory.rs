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
        1, 0, 0, 0, 1, 0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0, 14, 0, 0, 0, 0, 0, 0, 0, 40, 0, 0, 0, 8,
        0, 0, 0,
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

#[test]
fn rejects_cross_series_overlap_and_inverted_entry_times() {
    use blackbox_segment::directory::DirectoryError;

    let a = entry(1, 32, 7, 7);
    let b = entry(2, 39, 7, 7);
    for entries in [vec![a, b], vec![b, a]] {
        let bytes: Vec<_> = entries
            .into_iter()
            .flat_map(DirectoryEntry::to_bytes)
            .collect();
        assert_eq!(
            BlockDirectory::from_bytes(&bytes, 32..80),
            Err(DirectoryError::OverlappingExtents { offset: 39 })
        );
    }
    let inverted = entry(1, 40, i64::MAX, i64::MIN);
    assert_eq!(
        BlockDirectory::new(vec![a, inverted], 32..80),
        Err(DirectoryError::InvertedTimeBounds { offset: 40 })
    );
}

#[test]
fn selects_at_extreme_times_and_handles_inverted_queries() {
    let low = entry(1, 40, i64::MIN, i64::MIN);
    let high = entry(1, 32, i64::MAX, i64::MAX);
    let directory = BlockDirectory::new(vec![high, low], 32..48).unwrap();
    let selected: Vec<_> = directory
        .select(SeriesId(1), i64::MIN, i64::MAX)
        .copied()
        .collect();
    assert_eq!(selected, vec![low, high]);
    assert_eq!(
        directory.select(SeriesId(1), i64::MIN, i64::MIN).next(),
        Some(&low)
    );
    assert_eq!(
        directory.select(SeriesId(1), i64::MAX, i64::MAX).next(),
        Some(&high)
    );
    assert_eq!(directory.select(SeriesId(1), i64::MAX, i64::MIN).count(), 0);
}

#[test]
fn rejects_invalid_extents_and_partial_entries() {
    use blackbox_segment::directory::DirectoryError;

    let valid = entry(1, 32, 0, 0);
    for empty in [
        DirectoryEntry { len: 0, ..valid },
        DirectoryEntry {
            sample_count: 0,
            ..valid
        },
    ] {
        assert_eq!(
            BlockDirectory::new(vec![empty], 32..40),
            Err(DirectoryError::EmptyBlock { offset: 32 })
        );
    }
    for region in [33..40, 32..39] {
        assert_eq!(
            BlockDirectory::new(vec![valid], region),
            Err(DirectoryError::ExtentOutsideBlockRegion { offset: 32 })
        );
    }
    let offset = u32::MAX - 7;
    assert_eq!(
        BlockDirectory::new(vec![entry(1, offset, 0, 0)], 32..u32::MAX),
        Err(DirectoryError::ExtentOverflow { offset })
    );
    assert_eq!(
        BlockDirectory::from_bytes(&valid.to_bytes()[..31], 32..40),
        Err(DirectoryError::InvalidByteLength)
    );
    assert!(BlockDirectory::from_bytes(&[], 32..32)
        .unwrap()
        .entries()
        .is_empty());
}
