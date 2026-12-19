use blackbox_wal::{ChannelKey, ChannelKeyError, SeriesId};
use std::collections::HashMap;

#[test]
fn reordered_tags_resolve_to_the_same_catalog_entry() {
    let key = ChannelKey::new("imu", &[("unit", "m/s"), ("axis", "x")]).unwrap();
    assert_eq!(key.tags()[0].0, "axis");
    let catalog = HashMap::from([(key, SeriesId(7))]);

    let reordered = ChannelKey::new("imu", &[("axis", "x"), ("unit", "m/s")]).unwrap();
    let other_value = ChannelKey::new("imu", &[("axis", "y"), ("unit", "m/s")]).unwrap();
    let other_name = ChannelKey::new("gps", &[("axis", "x"), ("unit", "m/s")]).unwrap();

    assert_eq!(catalog.get(&reordered), Some(&SeriesId(7)));
    assert_eq!(catalog.get(&other_value), None);
    assert_eq!(catalog.get(&other_name), None);
}

#[test]
fn rejects_repeated_keys_regardless_of_value() {
    for tags in [[("a", "1"), ("a", "1")], [("a", "1"), ("a", "2")]] {
        assert_eq!(
            ChannelKey::new("imu", &tags),
            Err(ChannelKeyError::DuplicateTagKey)
        );
    }
}

#[test]
fn delimiters_do_not_change_field_boundaries() {
    let embedded = ChannelKey::new("imu", &[("axis", "x,unit=m/s")]).unwrap();
    let separate = ChannelKey::new("imu", &[("axis", "x"), ("unit", "m/s")]).unwrap();
    assert_ne!(embedded, separate);

    let in_key = ChannelKey::new("imu", &[("axis=x", "y")]).unwrap();
    let in_value = ChannelKey::new("imu", &[("axis", "x=y")]).unwrap();
    assert_ne!(in_key, in_value);
}

#[test]
fn empty_and_non_normalized_strings_are_preserved() {
    let empty_tag = ChannelKey::new("", &[("", "")]).unwrap();
    assert_eq!(empty_tag.name(), "");
    assert_eq!(empty_tag.tags(), &[(String::new(), String::new())]);
    assert_ne!(empty_tag, ChannelKey::new("", &[]).unwrap());

    let composed = ChannelKey::new("é", &[("Label", " Ω\0 ")]).unwrap();
    let decomposed = ChannelKey::new("e\u{301}", &[("Label", " Ω\0 ")]).unwrap();
    assert_eq!(composed.name(), "é");
    assert_eq!(composed.tags()[0].0, "Label");
    assert_eq!(composed.tags()[0].1, " Ω\0 ");
    assert_ne!(composed, decomposed);
}

#[test]
fn rejects_nonadjacent_repeated_keys() {
    let tags = [("a", "first"), ("b", "middle"), ("a", "last")];

    assert_eq!(
        ChannelKey::new("imu", &tags),
        Err(ChannelKeyError::DuplicateTagKey)
    );
}
