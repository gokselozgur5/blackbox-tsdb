use std::fs::{self, OpenOptions};
use std::path::PathBuf;

use blackbox_wal::{ChannelKey, LockedWal, SeriesCatalog, SeriesId};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_file(&self.0).unwrap();
    }
}

#[test]
fn exports_ids_and_canonical_tag_strings_before_and_after_reopen() {
    let path = std::env::temp_dir().join(format!("blackbox-catalog-export-{}", std::process::id()));
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    let file = options.clone().create_new(true).open(&path).unwrap();
    let fixture = Fixture(path);
    let expected = [
        (SeriesId(0), "z", vec![("rack", "ö"), ("zone", "east")]),
        (SeriesId(1), "a", vec![]),
    ];
    let assert_export = |catalog: &SeriesCatalog<'_, LockedWal>| {
        let rows: Vec<_> = catalog
            .iter()
            .map(|(id, key)| {
                let tags = key.tags().iter().map(|(k, v)| (k.as_str(), v.as_str()));
                (id, key.name(), tags.collect::<Vec<_>>())
            })
            .collect();
        assert_eq!(rows, expected);
    };
    {
        let mut locked = LockedWal::lock(file).unwrap();
        let mut catalog = SeriesCatalog::open(&mut locked).unwrap();
        let tagged = ChannelKey::new("z", &[("zone", "east"), ("rack", "ö")]).unwrap();
        let plain = ChannelKey::new("a", &[]).unwrap();
        catalog.register(tagged).unwrap();
        catalog.register(plain).unwrap();
        assert_export(&catalog);
    }
    let original = fs::read(&fixture.0).unwrap();
    let file = options.open(&fixture.0).unwrap();
    let mut locked = LockedWal::lock(file).unwrap();
    assert_export(&SeriesCatalog::open(&mut locked).unwrap());
    assert_eq!(fs::read(&fixture.0).unwrap(), original);
}
