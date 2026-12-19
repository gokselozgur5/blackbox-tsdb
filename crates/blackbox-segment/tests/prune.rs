use blackbox_segment::{
    blocks::SeriesId,
    directory::{BlockDirectory, DirectoryEntry},
    prune::{prune, PruneError},
};

fn entry(series: u32, offset: u32, min_t_ns: i64, max_t_ns: i64) -> DirectoryEntry {
    DirectoryEntry {
        series_id: SeriesId(series),
        sample_count: 1,
        min_t_ns,
        max_t_ns,
        offset,
        len: 1,
    }
}

#[test]
fn matches_linear_overlap_oracle_in_physical_order() {
    let physical = [
        entry(1, 0, 10, 20),
        entry(2, 1, 0, 20),
        entry(1, 2, 0, 30),
        entry(1, 3, 2, 5),
        entry(1, 4, i64::MIN, i64::MIN),
        entry(1, 5, i64::MAX, i64::MAX),
    ];
    let directory = BlockDirectory::new(physical.to_vec(), 0..6).unwrap();
    for (series, start, end) in [
        (1, 5, 10),
        (1, 20, 20),
        (2, 5, 10),
        (1, i64::MIN, i64::MIN),
        (1, i64::MAX, i64::MAX),
        (1, i64::MIN, i64::MAX),
    ] {
        let series = SeriesId(series);
        let expected: Vec<_> = physical
            .iter()
            .filter(|e| e.series_id == series && start.max(e.min_t_ns) <= end.min(e.max_t_ns))
            .map(|e| e.offset)
            .collect();
        let actual: Vec<_> = prune(&directory, series, start, end)
            .unwrap()
            .into_iter()
            .map(|e| e.offset)
            .collect();
        assert_eq!(actual, expected, "{series:?} {start}..={end}");
    }
}

#[test]
fn disjoint_queries_select_no_blocks_and_reversed_bounds_are_rejected() {
    let directory =
        BlockDirectory::new(vec![entry(1, 0, 10, 20), entry(1, 1, 30, 40)], 0..2).unwrap();
    for (series, start, end) in [(1, 0, 9), (1, 21, 29), (1, 41, 50), (2, 10, 40)] {
        assert!(prune(&directory, SeriesId(series), start, end)
            .unwrap()
            .is_empty());
    }
    assert_eq!(
        prune(&directory, SeriesId(1), i64::MAX, i64::MIN),
        Err(PruneError::ReversedBounds {
            start_ns: i64::MAX,
            end_ns: i64::MIN,
        })
    );
    let empty = BlockDirectory::new(Vec::new(), 0..0).unwrap();
    assert!(prune(&empty, SeriesId(1), i64::MIN, i64::MAX)
        .unwrap()
        .is_empty());
}
