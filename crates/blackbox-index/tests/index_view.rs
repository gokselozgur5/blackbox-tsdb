use blackbox_index::{TagIndex, TagPredicate};
use blackbox_wal::{ChannelKey, SeriesId};

fn axis(value: &str) -> ChannelKey {
    ChannelKey::new("imu", &[("axis", value)]).unwrap()
}

fn equal_axis(value: &str) -> [TagPredicate; 1] {
    [TagPredicate::Equal {
        key: "axis".into(),
        value: value.into(),
    }]
}

#[test]
fn old_matcher_view_stays_open_while_a_new_generation_adds_a_series() {
    let mut index = TagIndex::new();
    index.insert(SeriesId(0), &axis("x")).unwrap();
    let view = index.view();
    let pred = equal_axis("x");
    assert_eq!(view.select(&pred), vec![SeriesId(0)]);

    index.insert(SeriesId(1), &axis("x")).unwrap();

    assert_eq!(view.select(&pred), vec![SeriesId(0)]);
    assert_eq!(index.select(&pred), vec![SeriesId(0), SeriesId(1)]);
    assert_eq!(index.view().select(&pred), vec![SeriesId(0), SeriesId(1)]);
}
