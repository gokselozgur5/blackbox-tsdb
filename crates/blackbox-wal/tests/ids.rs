use blackbox_wal::{ChannelKey, SeriesId, SeriesIdExhausted, SeriesRegistry};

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

#[test]
fn final_identifier_exhausts_new_registrations() {
    let last = SeriesId(u32::MAX);
    let mut registry = SeriesRegistry::with_first_id(last);
    let existing = ChannelKey::new("existing", &[]).unwrap();
    let new = ChannelKey::new("new", &[]).unwrap();

    assert_eq!(registry.register(existing.clone()), Ok(last));
    assert_eq!(registry.register(new), Err(SeriesIdExhausted));
    assert_eq!(registry.register(existing), Ok(last));
}
