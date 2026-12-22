use blackbox_query::merge::{merge, merge_selected};
use blackbox_segment::blocks::{Sample, SeriesId};
use std::cell::Cell;

fn cursor(source: usize) -> impl Iterator<Item = Result<Sample, ()>> {
    [1, 4].into_iter().map(move |t_ns| {
        Ok(Sample {
            t_ns,
            value: source as f64,
        })
    })
}

#[test]
fn sparse_selection_matches_filtered_full_merge_and_opens_only_selected_inputs() {
    let channels = [3, 1, 3, 4, 2, 8].map(SeriesId);
    let selected = [SeriesId(8), SeriesId(3)];
    let sources = channels.into_iter().enumerate();
    let full = merge(sources.clone().map(|(index, id)| (id, cursor(index)))).unwrap();
    let expected: Vec<_> = full
        .map(Result::unwrap)
        .filter(|(id, _)| selected.contains(id))
        .collect();

    let opens = channels.map(|_| Cell::new(0));
    let factories = sources.zip(&opens).map(|((index, id), count)| {
        (id, move || {
            count.set(count.get() + 1);
            Ok(cursor(index))
        })
    });
    let actual = merge_selected(factories, &selected)
        .unwrap()
        .collect::<Result<Vec<_>, _>>();
    assert_eq!(Ok(expected), actual);
    assert_eq!(opens.map(Cell::into_inner), [1, 0, 1, 0, 0, 1]);
}

