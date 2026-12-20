use blackbox_index::{TagIndex, TagPredicate};
use blackbox_wal::{ChannelKey, SeriesId};

fn rows() -> Vec<(SeriesId, ChannelKey)> {
    [
        (0, &[("axis", "x"), ("unit", "m")][..]),
        (1, &[("axis", "y"), ("unit", "m")]),
        (2, &[("axis", "x"), ("unit", "rad")]),
        (3, &[("axis", "x")]),
        (4, &[("axis", "z"), ("unit", "m")]),
    ]
    .into_iter()
    .map(|(id, tags)| (SeriesId(id), ChannelKey::new("imu", tags).unwrap()))
    .collect()
}

fn scan(rows: &[(SeriesId, ChannelKey)], preds: &[TagPredicate]) -> Vec<SeriesId> {
    rows.iter()
        .filter(|(_, ch)| preds.iter().all(|p| hit(ch, p)))
        .map(|(id, _)| *id)
        .collect()
}

fn hit(ch: &ChannelKey, pred: &TagPredicate) -> bool {
    ch.tags().iter().any(|(k, v)| match pred {
        TagPredicate::Equal { key, value } => k == key && v == value,
        TagPredicate::AnyOf { key, values } => k == key && values.iter().any(|want| want == v),
    })
}

#[test]
fn union_and_intersection_match_a_direct_scan() {
    let rows = rows();
    let mut index = TagIndex::new();
    for (id, ch) in &rows {
        index.insert(*id, ch).unwrap();
    }
    let union = [TagPredicate::AnyOf {
        key: "axis".into(),
        values: vec!["x".into(), "y".into()],
    }];
    let both = [
        union[0].clone(),
        TagPredicate::Equal {
            key: "unit".into(),
            value: "m".into(),
        },
    ];
    assert_eq!(index.select(&union), scan(&rows, &union));
    assert_eq!(index.select(&both), scan(&rows, &both));
}

#[test]
fn unknown_values_are_empty_and_results_stay_unique() {
    let rows = rows();
    let mut index = TagIndex::new();
    for (id, ch) in &rows {
        index.insert(*id, ch).unwrap();
        index.insert(*id, ch).unwrap();
    }
    let unknown = [TagPredicate::Equal {
        key: "axis".into(),
        value: "missing".into(),
    }];
    let mixed = [TagPredicate::AnyOf {
        key: "axis".into(),
        values: vec!["x".into(), "x".into(), "missing".into()],
    }];
    assert!(index.select(&unknown).is_empty());
    assert!(index
        .select(&[TagPredicate::AnyOf {
            key: "nope".into(),
            values: vec!["x".into()],
        }])
        .is_empty());
    let matched = index.select(&mixed);
    assert_eq!(matched, scan(&rows, &mixed));
    assert_eq!(matched, {
        let mut unique = matched.clone();
        unique.sort();
        unique.dedup();
        unique
    });
}
