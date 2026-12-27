use blackbox_query::merge::{merge, merge_resumable, Continuation, ResumeError};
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

#[test]
fn a_continuation_from_another_snapshot_is_refused() {
    let (_, position) = take(None, 1);
    let refused = merge_resumable(8, Some(&position), inputs()).err();
    assert_eq!(refused, Some(ResumeError::Snapshot));
}

#[test]
fn inputs_that_do_not_match_the_continuation_are_refused() {
    let (_, position) = take(None, 2);
    let refused = |inputs| merge_resumable(7, Some(&position), inputs).err();
    let mut fewer = inputs();
    fewer.pop();
    assert_eq!(refused(fewer), Some(ResumeError::Inputs));
    let mut reordered = inputs();
    reordered.swap(0, 1);
    assert_eq!(refused(reordered), Some(ResumeError::Inputs));
    let mut short = inputs();
    short[1].1.next();
    short[1].1.next();
    assert_eq!(refused(short), Some(ResumeError::Inputs));
}

#[test]
fn a_cursor_error_while_skipping_is_the_source_error() {
    let rows = [
        Ok(Sample {
            t_ns: 1,
            value: 1.0,
        }),
        Err("broken"),
    ];
    let one = |row| vec![(SeriesId(1), std::iter::once(row))];
    let mut merged = merge_resumable(7, None, one(rows[0])).unwrap();
    assert!(merged.next().is_some());
    let position = merged.continuation();
    let refused = merge_resumable(7, Some(&position), one(rows[1])).err();
    assert_eq!(refused, Some(ResumeError::Source("broken")));
}
