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
