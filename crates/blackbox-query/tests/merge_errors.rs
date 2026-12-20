use blackbox_query::merge::merge;
use blackbox_segment::blocks::{Sample, SeriesId};

type Src = (SeriesId, &'static [(i64, f64)], &'static str);

const LOW: Src = (SeriesId(1), &[(1, 1.0), (5, 2.0)], "low");
const HIGH: Src = (SeriesId(2), &[(3, 3.0), (5, 4.0)], "high");
const LOW_MIN: Src = (SeriesId(1), &[(5, 2.0)], "low");
const HIGH_MIN: Src = (SeriesId(2), &[(5, 4.0)], "high");

fn sample(t_ns: i64, value: f64) -> Sample {
    Sample { t_ns, value }
}

fn expected_prefix(sources: [Src; 2]) -> Vec<(SeriesId, Sample)> {
    let mut rows: Vec<_> = sources
        .into_iter()
        .flat_map(|(id, samples, _)| samples.iter().map(move |&(t, v)| (id, sample(t, v))))
        .collect();
    rows.sort_by_key(|(id, s)| (s.t_ns, *id));
    rows.truncate(rows.iter().position(|(_, s)| s.t_ns == 5).unwrap() + 1);
    rows
}

fn replay(order: [Src; 2]) -> (Vec<(SeriesId, Sample)>, Option<&'static str>) {
    let inputs = order.into_iter().map(|(id, samples, err)| {
        let cursor = samples
            .iter()
            .map(|&(t, v)| Ok(sample(t, v)))
            .chain(std::iter::once(Err(err)));
        (id, cursor)
    });
    let mut prefix = Vec::new();
    for row in merge(inputs).expect("priming") {
        match row {
            Ok(sample) => prefix.push(sample),
            Err(err) => return (prefix, Some(err)),
        }
    }
    (prefix, None)
}

fn independent_want(sources: [Src; 2]) -> (Vec<(SeriesId, Sample)>, Option<&'static str>) {
    let err = if sources[0].0 < sources[1].0 {
        sources[0].2
    } else {
        sources[1].2
    };
    (expected_prefix(sources), Some(err))
}

fn check(order: [Src; 2], sources: [Src; 2]) {
    let got = replay(order);
    let want = independent_want(sources);
    if got != want {
        let min = [LOW_MIN, HIGH_MIN];
        let min_order = if order[0].0 == LOW.0 {
            min
        } else {
            [HIGH_MIN, LOW_MIN]
        };
        let min_got = replay(min_order);
        let min_want = independent_want(min);
        if min_got != min_want {
            panic!(
                "smallest mismatching input {min_order:?}: got {min_got:?} expected {min_want:?}"
            );
        }
        panic!("smallest mismatching input {order:?}: got {got:?} expected {want:?}");
    }
}

#[test]
fn permuted_source_order_keeps_the_same_first_error() {
    check([LOW, HIGH], [LOW, HIGH]);
    check([HIGH, LOW], [LOW, HIGH]);
}

#[test]
fn every_run_keeps_the_same_error_and_emitted_prefix() {
    for _ in 0..8 {
        check([LOW, HIGH], [LOW, HIGH]);
        check([HIGH, LOW], [LOW, HIGH]);
    }
}
