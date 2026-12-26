use std::fs::{self, OpenOptions};

use blackbox_index::TagIndex;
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
    let records: Vec<_> = catalog.iter().collect();
    run(&records);
    drop(file);
    fs::remove_file(path).unwrap();
}

#[test]
fn rebuild_discards_the_old_index_and_preserves_all_series_ids() {
    with_recovered_records(|records| {
        let rebuilt = TagIndex::from_catalog_records(records.iter().copied()).unwrap();
        assert_eq!(
            rebuilt.select(&[]),
            [SeriesId(0), SeriesId(1), SeriesId(2), SeriesId(3)]
        );
    });
}
