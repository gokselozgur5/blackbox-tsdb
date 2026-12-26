use std::fs::{self, OpenOptions};

use blackbox_index::{TagIndex, TagPredicate};
use blackbox_wal::{ChannelKey, LockedWal, SeriesCatalog, SeriesId};

fn with_recovered_records(run: impl FnOnce(&[(SeriesId, &ChannelKey)])) {
    let path = std::env::temp_dir().join(format!(
        "blackbox-rebuild-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap()
    ));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    {
        let mut file = LockedWal::lock(file).unwrap();
        let mut catalog = SeriesCatalog::open(&mut file).unwrap();
        for (name, tags) in [
            ("zulu", &[("site", "west"), ("axis", "x")][..]),
            ("alpha", &[("site", "east"), ("axis", "y")][..]),
            ("middle", &[("site", "west"), ("axis", "z")][..]),
            ("untagged", &[][..]),
        ] {
            catalog
                .register(ChannelKey::new(name, tags).unwrap())
                .unwrap();
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let mut file = LockedWal::lock(file).unwrap();
    let catalog = SeriesCatalog::open(&mut file).unwrap();
    let mut records: Vec<_> = catalog.iter().collect();
    records.swap(0, 2);
    assert_eq!(
        records.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [SeriesId(2), SeriesId(1), SeriesId(0), SeriesId(3)]
    );
    run(&records);
    drop(file);
    fs::remove_file(path).unwrap();
}

#[test]
fn rebuild_discards_the_old_index_and_preserves_all_series_ids() {
    with_recovered_records(|records| {
        let mut old = TagIndex::new();
        old.insert(SeriesId(99), &ChannelKey::new("stale", &[]).unwrap())
            .unwrap();
        drop(old);

        let rebuilt = TagIndex::from_catalog_records(records.iter().copied()).unwrap();
        assert_eq!(
            rebuilt.select(&[]),
            [SeriesId(0), SeriesId(1), SeriesId(2), SeriesId(3)]
        );
    });
}

#[test]
fn rebuilt_lookups_match_a_direct_scan() {
    with_recovered_records(|records| {
        let rebuilt = TagIndex::from_catalog_records(records.iter().copied()).unwrap();
        for (key, values) in [
            ("site", vec!["west"]),
            ("axis", vec!["x", "y", "x", "missing"]),
            ("missing", vec!["west"]),
        ] {
            let mut expected: Vec<_> = records
                .iter()
                .filter(|(_, channel)| {
                    channel
                        .tags()
                        .iter()
                        .any(|(tag, value)| tag == key && values.iter().any(|want| value == want))
                })
                .map(|(id, _)| *id)
                .collect();
            expected.sort_unstable();

            let predicate = if values.len() == 1 {
                TagPredicate::Equal {
                    key: key.into(),
                    value: values[0].into(),
                }
            } else {
                TagPredicate::AnyOf {
                    key: key.into(),
                    values: values.into_iter().map(str::to_owned).collect(),
                }
            };
            assert_eq!(rebuilt.select(&[predicate]), expected);
        }
    });
}
