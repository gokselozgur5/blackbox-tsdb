use blackbox_query::asof::{backward, AsofRow};
use blackbox_query::asof_resume::AsofResume;
use blackbox_segment::blocks::Sample;

fn sample(t_ns: i64, value: f64) -> Sample {
    Sample { t_ns, value }
}

fn row(left: Sample, right: Option<Sample>) -> AsofRow {
    AsofRow { left, right }
}

#[test]
fn pages_slow_reference_and_fast_measured_at_different_boundaries() {
    let measured = [
        sample(0, 1.0),
        sample(5, 2.0),
        sample(9, 3.0),
        sample(12, 4.0),
        sample(15, 5.0),
    ];
    let reference = [sample(4, 10.0), sample(10, 20.0), sample(14, 30.0)];
    let mut resume = AsofResume::new(None);
    let mut rows = resume.push(&measured[..2], &reference[..1]);
    rows.extend(resume.push(&measured[2..4], &reference[1..2]));
    rows.extend(resume.push(&measured[4..], &reference[2..]));
    assert_eq!(
        rows,
        [
            row(measured[0], None),
            row(measured[1], Some(reference[0])),
            row(measured[2], Some(reference[0])),
            row(measured[3], Some(reference[1])),
            row(measured[4], Some(reference[2])),
        ]
    );
    assert_eq!(measured[2], sample(9, 3.0));
    assert_eq!(reference[0], sample(4, 10.0));
}

#[test]
fn matches_one_shot_join_and_keeps_last_reference_only_while_eligible() {
    let measured = [
        sample(0, 1.0),
        sample(5, 2.0),
        sample(9, 3.0),
        sample(12, 4.0),
    ];
    let reference = [sample(4, 10.0), sample(10, 20.0)];
    let mut resume = AsofResume::new(Some(2));
    let mut rows = resume.push(&measured[..2], &reference[..1]);
    rows.extend(resume.push(&measured[2..], &reference[1..]));
    assert_eq!(rows, backward(&measured, &reference, Some(2)));
    assert_eq!(rows[1].right, Some(reference[0]));
    assert_eq!(rows[2].right, None);
    assert_eq!(rows[3].right, Some(reference[1]));
    assert_eq!(measured[2], sample(9, 3.0));
    assert_eq!(reference[0], sample(4, 10.0));
}

#[test]
fn matches_one_shot_when_future_reference_stays_pending() {
    let measured = [
        sample(0, 1.0),
        sample(5, 2.0),
        sample(9, 3.0),
        sample(12, 4.0),
    ];
    let reference = [sample(4, 10.0), sample(10, 20.0)];
    let expected = backward(&measured, &reference, None);

    let mut first = AsofResume::new(None);
    let mut rows = first.push(&measured[..2], &reference);
    rows.extend(first.push(&measured[2..], &[]));
    assert_eq!(rows, expected);
    assert_eq!(rows[2], row(measured[2], Some(reference[0])));

    let mut second = AsofResume::new(None);
    let mut rows = second.push(&measured[..1], &reference);
    rows.extend(second.push(&measured[1..3], &[]));
    rows.extend(second.push(&measured[3..], &[]));
    assert_eq!(rows, expected);
}

#[test]
fn a_page_without_measured_samples_keeps_the_state() {
    let (measured, carried, newer) = (sample(10, 1.0), sample(5, 2.0), sample(12, 3.0));
    let mut resume = AsofResume::new(None);
    resume.push(&[measured], &[carried]);
    let before = resume.clone();
    assert_eq!(resume.push(&[], &[]), []);
    assert_eq!(resume, before);

    let mut one_call = AsofResume::new(None);
    one_call.push(&[measured], &[carried, newer]);
    assert_eq!(resume.push(&[], &[newer]), []);
    assert_eq!(resume, one_call);

    let later = sample(20, 4.0);
    assert_eq!(resume.push(&[later], &[]), [row(later, Some(newer))]);
}

#[test]
fn a_reference_sample_that_arrives_late_serves_only_later_measured_samples() {
    let (measured, reference, later) = (sample(12, 4.0), sample(10, 20.0), sample(20, 5.0));
    let mut resume = AsofResume::new(None);
    assert_eq!(resume.push(&[measured], &[]), [row(measured, None)]);
    assert_eq!(resume.push(&[], &[reference]), []);
    assert_eq!(resume.push(&[later], &[]), [row(later, Some(reference))]);
    assert_eq!(
        backward(&[measured], &[reference], None),
        [row(measured, Some(reference))]
    );
}
