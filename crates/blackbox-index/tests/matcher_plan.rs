use blackbox_index::{container_reads, reset_container_reads, PostingList, TagIndex, TagPredicate};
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

#[test]
fn disjoint_predicate_avoids_container_reads() {
    let mut index = TagIndex::new();
    let narrow = ChannelKey::new("imu", &[("unit", "one")]).unwrap();
    index.insert(SeriesId(1), &narrow).unwrap();
    let mut wide_list = PostingList::new();
    for high in 1..5u32 {
        let id = SeriesId(high << 16);
        let wide = ChannelKey::new("imu", &[("axis", "wide")]).unwrap();
        index.insert(id, &wide).unwrap();
        wide_list.insert(id);
    }
    let mut narrow_list = PostingList::new();
    narrow_list.insert(SeriesId(1));
    let naive = narrow_list.container_count() + wide_list.container_count();
    let wide = TagPredicate::Equal {
        key: "axis".into(),
        value: "wide".into(),
    };
    let one = TagPredicate::Equal {
        key: "unit".into(),
        value: "one".into(),
    };
    reset_container_reads();
    assert!(index.select(&[wide, one]).is_empty());
    assert!(naive > container_reads());
}
