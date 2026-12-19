use blackbox_query::merge::merge;
use blackbox_segment::blocks::{Sample, SeriesId};

#[test]
fn matches_stable_reference_sort_for_mixed_channels() {
    let inputs = [
        (SeriesId(4), [-5, 3, 3, 12]),
        (SeriesId(2), [-3, 3, 8, 15]),
        (SeriesId(4), [-5, 3, 3, 12]),
        (SeriesId(4), [-1, 3, 7, 12]),
    ];
    let sources = inputs
        .into_iter()
        .enumerate()
        .map(|(source, (series, times))| {
            let samples = times.into_iter().enumerate().map(move |(position, t_ns)| {
                Ok::<_, ()>(Sample {
                    t_ns,
                    value: if source == 2 {
                        position
                    } else {
                        source * 4 + position
                    } as f64,
                })
            });
            (series, samples)
        });
    let mut expected: Vec<_> = sources
        .clone()
        .flat_map(|(series, cursor)| cursor.map(move |sample| (series, sample.unwrap())))
        .collect();
    expected.sort_by_key(|(series, sample)| (sample.t_ns, *series));

    let actual = merge(sources).unwrap().collect::<Result<Vec<_>, _>>();
    assert_eq!(actual, Ok(expected));
}
