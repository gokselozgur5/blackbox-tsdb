use blackbox_query::aggregate::{ContinuationError, PartialAggregate, WindowAggregate};
use blackbox_query::windows::Window;

const PAGES: [(i64, f64); 3] = [(1, 1.0), (5, 3.0), (9, 2.0)];

fn three_pages() -> PartialAggregate {
    let mut state = PartialAggregate::new(10).unwrap();
    for (t_ns, value) in PAGES {
        assert_eq!(state.push(&[t_ns], &[value]), Ok(Vec::new()));
    }
    state
}

#[test]
fn one_window_split_over_three_pages_is_emitted_once_at_eof() {
    let mut state = three_pages();
    let whole = WindowAggregate {
        window: Window {
            left_ns: 0,
            right_ns: 10,
        },
        min: 1.0,
        max: 3.0,
        sum: 6.0,
        count: 3,
    };
    assert_eq!(state.finish(), Some(whole));
    assert_eq!(state.finish(), None);
}

#[test]
fn a_continuation_with_another_width_is_rejected_and_emits_nothing() {
    let saved = three_pages();
    assert_eq!(
        saved.resume(20),
        Err(ContinuationError::WidthMismatch {
            saved: 10,
            requested: 20
        })
    );
    assert_eq!(saved.resume(10), Ok(saved.clone()));
}
