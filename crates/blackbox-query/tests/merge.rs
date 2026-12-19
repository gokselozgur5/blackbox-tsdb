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

#[test]
fn handles_empty_inputs_and_a_single_live_cursor() {
    let empty = std::iter::empty::<(SeriesId, std::vec::IntoIter<Result<Sample, ()>>)>();
    assert_eq!(merge(empty).unwrap().next(), None);

    let series = SeriesId(1);
    let sample = Sample {
        t_ns: i64::MIN,
        value: -0.0,
    };
    let inputs = [
        (series, Vec::new().into_iter()),
        (series, vec![Ok::<_, ()>(sample)].into_iter()),
    ];
    let mut cursor = merge(inputs).unwrap();
    let (actual_series, actual) = cursor.next().unwrap().unwrap();
    assert_eq!(actual_series, series);
    assert_eq!(actual.t_ns, sample.t_ns);
    assert_eq!(actual.value.to_bits(), sample.value.to_bits());
    assert_eq!(cursor.next(), None);
    assert_eq!(cursor.next(), None);
}

#[test]
fn reports_the_first_priming_error_in_input_order() {
    let inputs = [
        (SeriesId(9), [Err::<Sample, _>("first")].into_iter()),
        (SeriesId(1), [Err("second")].into_iter()),
    ];
    assert!(matches!(merge(inputs), Err("first")));
}

#[test]
fn reports_refill_error_after_the_selected_sample_and_stops() {
    let sample = Sample {
        t_ns: 7,
        value: 1.0,
    };
    let inputs = [
        (SeriesId(2), [Ok(sample), Err("higher series")].into_iter()),
        (SeriesId(1), [Ok(sample), Err("lower series")].into_iter()),
    ];
    let mut cursor = merge(inputs).unwrap();
    assert_eq!(cursor.next(), Some(Ok((SeriesId(1), sample))));
    assert_eq!(cursor.next(), Some(Err("lower series")));
    assert_eq!(cursor.next(), None);
    assert_eq!(cursor.next(), None);
}

#[test]
fn keeps_at_most_one_unemitted_sample_per_cursor() {
    use std::cell::Cell;

    let reads = [Cell::new(0), Cell::new(0), Cell::new(0)];
    let inputs = reads.iter().enumerate().map(|(source, reads)| {
        let cursor = (source as i64..).step_by(3).map(move |t_ns| {
            reads.set(reads.get() + 1);
            Ok::<_, ()>(Sample { t_ns, value: 0.0 })
        });
        (SeriesId(source as u32), cursor)
    });

    let mut cursor = merge(inputs).unwrap();
    assert_eq!(reads.each_ref().map(Cell::get), [1; 3]);
    let mut emitted = [0; 3];
    for t_ns in 0..300 {
        let (series, sample) = cursor.next().unwrap().unwrap();
        assert_eq!(sample.t_ns, t_ns);
        let source = series.0 as usize;
        emitted[source] += 1;
        for (reads, emitted) in reads.iter().zip(emitted) {
            assert!(reads.get() >= emitted);
            assert!(reads.get() - emitted <= 1);
        }
    }
}
