use blackbox_query::merge::merge;
use blackbox_segment::blocks::{Sample, SeriesId};

type Src = (SeriesId, &'static [(i64, f64)], &'static str);

const LOW: Src = (SeriesId(1), &[(1, 1.0), (5, 2.0)], "low");
const HIGH: Src = (SeriesId(2), &[(3, 3.0), (5, 4.0)], "high");

fn sample(t_ns: i64, value: f64) -> Sample {
    Sample { t_ns, value }
}

fn expected_prefix() -> Vec<(SeriesId, Sample)> {
    let mut rows: Vec<_> = [LOW, HIGH]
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

fn independent_want() -> (Vec<(SeriesId, Sample)>, Option<&'static str>) {
    let err = if LOW.0 < HIGH.0 { LOW.2 } else { HIGH.2 };
    (expected_prefix(), Some(err))
}

#[test]
fn permuted_source_order_keeps_the_same_first_error() {
    let want = independent_want();
    for order in [[LOW, HIGH], [HIGH, LOW]] {
        assert_eq!(replay(order), want);
    }
}

#[test]
fn every_run_keeps_the_same_error_and_emitted_prefix() {
    let want = independent_want();
    for _ in 0..8 {
        assert_eq!(replay([LOW, HIGH]), want);
        assert_eq!(replay([HIGH, LOW]), want);
    }
}
