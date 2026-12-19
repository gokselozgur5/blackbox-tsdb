use blackbox_index::TagDictionary;
use blackbox_wal::ChannelKey;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("tag-dictionary-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("create dictionary fixture: {error}"),
            }
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn reordered_catalog_tags_keep_their_identifiers_on_disk() {
    let fixture = Fixture::new();
    let path = fixture.0.join("dictionary");
    let first = ChannelKey::new("imu", &[("unit", "Ω\0"), ("axis", "x")]).unwrap();
    let second = ChannelKey::new("imu", &[("axis", "x"), ("unit", "Ω\0")]).unwrap();
    let mut dictionary = TagDictionary::default();
    let original = dictionary.intern_tags(&first).unwrap();
    dictionary.save(&path).unwrap();

    let mut loaded = TagDictionary::load(&path).unwrap();
    assert_eq!(loaded.intern_tags(&second).unwrap(), original);
    assert_eq!(loaded.resolve_tag(original[1]).unwrap(), ("unit", "Ω\0"));
    assert_eq!(
        loaded.decode_tag(&original[0].to_le_bytes()),
        Ok(original[0])
    );
    assert_eq!(loaded.encode().unwrap(), dictionary.encode().unwrap());
}

#[test]
fn missing_tags_and_empty_fields_are_distinct_after_reload() {
    use blackbox_index::{DictionaryError, StringId, TagRef};

    let fixture = Fixture::new();
    let path = fixture.0.join("dictionary");
    let missing = ChannelKey::new("", &[]).unwrap();
    let empty = ChannelKey::new("", &[("", "")]).unwrap();
    let mut dictionary = TagDictionary::default();
    let tag = dictionary.intern_tags(&empty).unwrap()[0];
    dictionary.save(&path).unwrap();

    let mut loaded = TagDictionary::load(&path).unwrap();
    assert!(loaded.intern_tags(&missing).unwrap().is_empty());
    assert_eq!(loaded.intern_tags(&empty).unwrap(), [tag]);
    assert_eq!(loaded.resolve_tag(tag), Ok(("", "")));

    let unknown = StringId(u32::MAX);
    for invalid in [
        TagRef {
            key: unknown,
            ..tag
        },
        TagRef {
            value: unknown,
            ..tag
        },
    ] {
        assert_eq!(
            loaded.decode_tag(&invalid.to_le_bytes()),
            Err(DictionaryError::UnknownString(unknown))
        );
    }
    assert_eq!(
        loaded.resolve_tags(&[tag, tag]),
        Err(DictionaryError::DuplicateTagKey(tag.key))
    );
    assert_eq!(
        loaded.decode_tag(&tag.to_le_bytes()[..7]),
        Err(DictionaryError::TruncatedReference)
    );
    assert_eq!(
        loaded.decode_tag(&[0; 9]),
        Err(DictionaryError::OversizeReference)
    );
}
