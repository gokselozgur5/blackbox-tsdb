use blackbox_query::merge::{merge, merge_resumable, Continuation};
use blackbox_segment::blocks::{Sample, SeriesId};
use std::{convert::Infallible, vec::IntoIter};

type Cursor = IntoIter<Result<Sample, Infallible>>;

fn inputs() -> Vec<(SeriesId, Cursor)> {
    let input = |id, rows: &[(i64, f64)]| {
        let rows = rows.iter().map(|&(t_ns, value)| Ok(Sample { t_ns, value }));
        (SeriesId(id), rows.collect::<Vec<_>>().into_iter())
    };
    vec![
        input(2, &[(1, 20.0)]),
        input(1, &[(1, 10.0), (1, 12.0)]),
        input(1, &[(1, 11.0)]),
    ]
}

/// Take up to `k` values from a resumed merge and return its continuation.
fn take(from: Option<&Continuation>, k: usize) -> (Vec<f64>, Continuation) {
    let mut merged = merge_resumable(7, from, inputs()).unwrap();
    let rows = merged.by_ref().take(k);
    let values = rows.map(|row| row.unwrap().1.value).collect();
    (values, merged.continuation())
}

#[test]
fn every_stop_point_in_a_timestamp_tie_resumes_the_exact_rest() {
    let full: Vec<_> = merge(inputs())
        .unwrap()
        .map(|row| row.unwrap().1.value)
        .collect();
    assert_eq!(full, [10.0, 12.0, 11.0, 20.0]);
    for k in 0..=full.len() {
        let (_, position) = take(None, k);
        assert_eq!(take(Some(&position), usize::MAX).0, full[k..], "k = {k}");
    }
}

#[test]
fn a_resumed_merge_keeps_counting_from_its_continuation() {
    let (_, first) = take(None, 1);
    let (values, second) = take(Some(&first), 1);
    assert_eq!(values, [12.0]);
    assert_eq!(take(Some(&second), usize::MAX).0, [11.0, 20.0]);
}
