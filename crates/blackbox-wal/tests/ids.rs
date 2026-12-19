use blackbox_wal::{ChannelKey, SeriesId, SeriesRegistry};

#[test]
fn repeated_registration_does_not_consume_an_identifier() {
    let mut registry = SeriesRegistry::default();
    let first = ChannelKey::new("imu", &[("unit", "m/s"), ("axis", "x")]).unwrap();
    let reordered = ChannelKey::new("imu", &[("axis", "x"), ("unit", "m/s")]).unwrap();
    let second = ChannelKey::new("imu", &[("axis", "y"), ("unit", "m/s")]).unwrap();

    assert_eq!(registry.register(first), Ok(SeriesId(0)));
    assert_eq!(registry.register(reordered), Ok(SeriesId(0)));
    assert_eq!(registry.register(second.clone()), Ok(SeriesId(1)));
    assert_eq!(registry.register(second), Ok(SeriesId(1)));
}

#[test]
fn delimiters_in_tags_preserve_distinct_channels() {
    let mut registry = SeriesRegistry::default();
    let embedded = ChannelKey::new("imu", &[("axis", "x,unit=m/s")]).unwrap();
    let separate = ChannelKey::new("imu", &[("axis", "x"), ("unit", "m/s")]).unwrap();

    assert_eq!(registry.register(embedded), Ok(SeriesId(0)));
    assert_eq!(registry.register(separate), Ok(SeriesId(1)));
}
