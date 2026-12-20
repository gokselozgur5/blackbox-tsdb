use blackbox_index::{TagIndex, TagPredicate};
use blackbox_wal::{ChannelKey, SeriesId};

fn scan(rows: &[(SeriesId, ChannelKey)], preds: &[TagPredicate]) -> Vec<SeriesId> {
    rows.iter()
        .filter(|(_, ch)| {
            preds.iter().all(|p| {
                ch.tags().iter().any(|(k, v)| match p {
                    TagPredicate::Equal { key, value } => k == key && v == value,
                    TagPredicate::AnyOf { key, values } => {
                        k == key && values.iter().any(|want| want == v)
                    }
                })
            })
        })
        .map(|(id, _)| *id)
        .collect()
}

#[test]
fn every_input_permutation_matches_a_direct_scan() {
    let tags: [&[(&str, &str)]; 4] = [
        &[("axis", "x"), ("unit", "m")],
        &[("axis", "y"), ("unit", "m")],
        &[("axis", "x"), ("unit", "rad")],
        &[("axis", "z"), ("unit", "m")],
    ];
    let rows: Vec<_> = tags
        .into_iter()
        .enumerate()
        .map(|(id, t)| (SeriesId(id as u32), ChannelKey::new("imu", t).unwrap()))
        .collect();
    let mut index = TagIndex::new();
    for (id, ch) in &rows {
        index.insert(*id, ch).unwrap();
    }
    let a = TagPredicate::AnyOf {
        key: "axis".into(),
        values: vec!["x".into(), "y".into()],
    };
    let b = TagPredicate::Equal {
        key: "unit".into(),
        value: "m".into(),
    };
    let expected = scan(&rows, &[a.clone(), b.clone()]);
    assert_eq!(index.select(&[a.clone(), b.clone()]), expected);
    assert_eq!(index.select(&[b, a]), expected);
}
