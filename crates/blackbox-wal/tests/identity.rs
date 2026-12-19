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
