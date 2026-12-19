use blackbox_wal::{Sample, SeriesId};
use std::{fs, path::PathBuf, time::SystemTime};

pub const SERIES: SeriesId = SeriesId(3);
pub const SAMPLE: Sample = Sample {
    t_ns: 29,
    value: 1.25,
};

pub const IMAGE: &[u8] = b"\
    \x42\x53\x45\x47\x01\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\
    \x1d\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x1d\x57\xda\xe6\
    \xa1\x12\x5b\xea\x03\x00\x00\x00\x01\x00\x00\x00\xa0\x00\x00\x00\
    \x40\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x1d\x3f\xf4\x00\x00\
    \x00\x00\x00\x00\x03\x00\x00\x00\x01\x00\x00\x00\x1d\x00\x00\x00\
    \x00\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\x20\x00\x00\x00\
    \x24\x00\x00\x00\x44\x00\x00\x00\x00\x00\x00\x00\xc5\xb2\x83\x79\
    \x47\x45\x53\x42";

pub struct Fixture(pub PathBuf);

impl Fixture {
    pub fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap();
        let path = std::env::temp_dir().join(format!(
            "blackbox-expire-{label}-{}-{}",
            std::process::id(),
            nonce.as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Fixture {
    pub fn append(&self, engine: &blackbox_engine::engine::Engine, sample: Sample) {
        use blackbox_wal::{LockedWal, WalAppender, WalHeader};

        let path = self.0.join("head.wal");
        if !path.exists() {
            fs::write(
                &path,
                WalHeader {
                    flags: 0,
                    created_ns: 0,
                }
                .encode(),
            )
            .unwrap();
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        let mut backend = LockedWal::lock(file).unwrap();
        engine
            .append(
                &mut WalAppender::open(&mut backend).unwrap(),
                SERIES,
                sample,
            )
            .unwrap();
    }
}

#[test]
fn publishes_reduced_view_while_an_older_snapshot_pins_the_file() {
    use blackbox_engine::{engine::Engine, retention::RetentionPolicy};

    let fixture = Fixture::new("pinned");
    let engine = Engine::new(Default::default());
    let path = fixture.0.join("old.seg");
    fixture.append(&engine, SAMPLE);
    engine.seal_file(&path, IMAGE.to_vec()).unwrap();
    let tail = Sample { t_ns: 30, ..SAMPLE };
    fixture.append(&engine, tail);
    let pinned = engine.snapshot().unwrap();
    let age = RetentionPolicy {
        max_age_ns: Some(1),
        max_bytes: None,
    };

    assert_eq!(engine.expire(age, 30).unwrap(), 0);
    assert_eq!(engine.expire(age, 31).unwrap(), 1);
    assert_eq!(pinned.scan(SERIES, 29, 30).unwrap(), [SAMPLE, tail]);
    assert_eq!(
        engine.snapshot().unwrap().scan(SERIES, 29, 30).unwrap(),
        [tail]
    );
    assert_eq!(engine.expire(age, 31).unwrap(), 0);
    engine.retry_retired().unwrap();
    assert_eq!(fs::read(&path).unwrap(), IMAGE);

    drop(pinned);
    engine.retry_retired().unwrap();
    assert!(!path.exists());
}

#[test]
fn failed_unlink_cannot_target_a_newer_publication() {
    use blackbox_engine::{
        engine::{Engine, EngineError},
        expire::ExpireError,
        retention::RetentionPolicy,
        seal::SealError,
    };

    let fixture = Fixture::new("retry");
    let engine = Engine::new(Default::default());
    let old = fixture.0.join("old.seg");
    let newer = fixture.0.join("newer.seg");
    fixture.append(&engine, SAMPLE);
    engine.seal_file(&old, IMAGE.to_vec()).unwrap();
    let policy = RetentionPolicy {
        max_bytes: Some(0),
        max_age_ns: None,
    };
    assert_eq!(engine.expire(policy, 29).unwrap(), 1);
    let result = engine.retry_retired_with(|path| {
        assert_eq!(path, old.canonicalize().unwrap());
        Err(std::io::ErrorKind::PermissionDenied.into())
    });
    assert!(matches!(result, Err(ExpireError::Unlink { source, .. })
        if source.kind() == std::io::ErrorKind::PermissionDenied));
    assert_eq!(fs::read(&old).unwrap(), IMAGE);

    fixture.append(&engine, SAMPLE);
    assert!(matches!(
        engine.seal_file(&old, IMAGE.to_vec()),
        Err(EngineError::Seal(SealError::Collision))
    ));
    engine.seal_file(&newer, IMAGE.to_vec()).unwrap();
    engine.retry_retired().unwrap();
    assert!(!old.exists());

    fixture.append(&engine, SAMPLE);
    engine.seal_file(&old, IMAGE.to_vec()).unwrap();
    engine
        .retry_retired_with(|_| panic!("completed retirement retried"))
        .unwrap();
    assert_eq!(fs::read(&old).unwrap(), IMAGE);
    assert_eq!(fs::read(&newer).unwrap(), IMAGE);
    assert_eq!(
        engine.snapshot().unwrap().scan(SERIES, 29, 29).unwrap(),
        [SAMPLE, SAMPLE]
    );
}

#[test]
fn retries_when_unlink_completed_before_the_error() {
    use blackbox_engine::{engine::Engine, retention::RetentionPolicy};

    let fixture = Fixture::new("absent");
    let engine = Engine::new(Default::default());
    let path = fixture.0.join("old.seg");
    fixture.append(&engine, SAMPLE);
    engine.seal_file(&path, IMAGE.to_vec()).unwrap();
    let policy = RetentionPolicy {
        max_bytes: Some(0),
        max_age_ns: None,
    };
    assert_eq!(engine.expire(policy, 29).unwrap(), 1);
    assert!(engine
        .retry_retired_with(|path| {
            fs::remove_file(path)?;
            Err(std::io::Error::other("directory sync failed"))
        })
        .is_err());
    assert!(!path.exists());

    engine.retry_retired().unwrap();
    engine
        .retry_retired_with(|_| panic!("completed retirement retried"))
        .unwrap();
    fixture.append(&engine, SAMPLE);
    engine.seal_file(&path, IMAGE.to_vec()).unwrap();
    assert_eq!(fs::read(path).unwrap(), IMAGE);
}

#[test]
fn generic_file_seal_rejects_a_destination_pending_cleanup() {
    use blackbox_engine::{
        engine::{Engine, EngineError},
        expire::ExpireError,
        retention::RetentionPolicy,
        seal::{FileSeal, SealError},
    };

    let fixture = Fixture::new("mixed");
    let engine = Engine::new(Default::default());
    let path = fixture.0.join("old.seg");
    fixture.append(&engine, SAMPLE);
    engine.seal_file(&path, IMAGE.to_vec()).unwrap();
    let policy = RetentionPolicy {
        max_bytes: Some(0),
        max_age_ns: None,
    };
    assert_eq!(engine.expire(policy, 29).unwrap(), 1);
    let result = engine.retry_retired_with(|path| {
        fs::remove_file(path)?;
        Err(std::io::Error::other("directory sync failed"))
    });
    assert!(matches!(result, Err(ExpireError::Unlink { .. })));
    assert!(!path.exists());

    fixture.append(&engine, SAMPLE);
    let mut storage = FileSeal::new(path.clone());
    assert!(matches!(
        engine.seal(&mut storage, IMAGE.to_vec()),
        Err(EngineError::Seal(SealError::Collision))
    ));
    assert!(!path.exists());
    assert_eq!(
        engine.snapshot().unwrap().scan(SERIES, 29, 29).unwrap(),
        [SAMPLE]
    );

    engine.retry_retired().unwrap();
    engine.seal(&mut storage, IMAGE.to_vec()).unwrap();
    assert_eq!(engine.expire(policy, 29).unwrap(), 0);
    engine.retry_retired().unwrap();
    assert_eq!(fs::read(path).unwrap(), IMAGE);
}

#[test]
fn both_seal_methods_respect_managed_paths_through_parent_aliases() {
    use blackbox_engine::{
        engine::{Engine, EngineError},
        retention::RetentionPolicy,
        seal::{FileSeal, SealError},
    };

    let fixture = Fixture::new("alias");
    let engine = Engine::new(Default::default());
    let path = fixture.0.join("old.seg");
    fs::create_dir(fixture.0.join("child")).unwrap();
    let alias = fixture.0.join("child/../old.seg");
    fixture.append(&engine, SAMPLE);
    engine.seal_file(&path, IMAGE.to_vec()).unwrap();
    fixture.append(&engine, SAMPLE);
    let mut storage = FileSeal::new(alias.clone());
    let assert_reserved = |storage: &mut FileSeal| {
        assert!(matches!(
            engine.seal(storage, IMAGE.to_vec()),
            Err(EngineError::Seal(SealError::Collision))
        ));
        assert!(matches!(
            engine.seal_file(&alias, IMAGE.to_vec()),
            Err(EngineError::Seal(SealError::Collision))
        ));
        assert_eq!(fs::read(&path).unwrap(), IMAGE);
    };

    assert_reserved(&mut storage);
    let policy = RetentionPolicy {
        max_bytes: Some(0),
        max_age_ns: None,
    };
    assert_eq!(engine.expire(policy, 29).unwrap(), 1);
    assert_reserved(&mut storage);
    engine.retry_retired().unwrap();
    engine.seal_file(&alias, IMAGE.to_vec()).unwrap();
    assert_eq!(fs::read(path).unwrap(), IMAGE);
}

#[test]
fn managed_seal_rejects_a_live_generic_file_destination() {
    use blackbox_engine::{
        engine::{Engine, EngineError},
        seal::{FileSeal, SealError},
    };

    let fixture = Fixture::new("generic-first");
    let engine = Engine::new(Default::default());
    let path = fixture.0.join("live.seg");
    fixture.append(&engine, SAMPLE);
    engine
        .seal(&mut FileSeal::new(path.clone()), IMAGE.to_vec())
        .unwrap();
    fixture.append(&engine, SAMPLE);

    assert!(matches!(
        engine.seal_file(&path, IMAGE.to_vec()),
        Err(EngineError::Seal(SealError::Collision))
    ));
    assert_eq!(fs::read(path).unwrap(), IMAGE);
    assert_eq!(
        engine.snapshot().unwrap().scan(SERIES, 29, 29).unwrap(),
        [SAMPLE, SAMPLE]
    );
}

#[test]
fn generic_file_survives_expiration_of_a_distinct_managed_file() {
    use blackbox_engine::{
        engine::{Engine, EngineError},
        retention::RetentionPolicy,
        seal::{FileSeal, SealError},
    };

    let fixture = Fixture::new("generic-retained");
    let engine = Engine::new(Default::default());
    let generic = fixture.0.join("generic.seg");
    let managed = fixture.0.join("managed.seg");
    fs::create_dir(fixture.0.join("child")).unwrap();
    let alias = fixture.0.join("child/../generic.seg");
    fixture.append(&engine, SAMPLE);
    engine
        .seal(&mut FileSeal::new(alias), IMAGE.to_vec())
        .unwrap();
    fixture.append(&engine, SAMPLE);
    assert!(matches!(
        engine.seal_file(&generic, IMAGE.to_vec()),
        Err(EngineError::Seal(SealError::Collision))
    ));
    assert!(matches!(
        engine.seal(&mut FileSeal::new(generic.clone()), IMAGE.to_vec()),
        Err(EngineError::Seal(SealError::Collision))
    ));

    engine.seal_file(&managed, IMAGE.to_vec()).unwrap();
    let policy = RetentionPolicy {
        max_bytes: Some(0),
        max_age_ns: None,
    };
    assert_eq!(engine.expire(policy, 29).unwrap(), 1);
    engine.retry_retired().unwrap();
    assert!(!managed.exists());
    assert_eq!(fs::read(generic).unwrap(), IMAGE);
    assert_eq!(
        engine.snapshot().unwrap().scan(SERIES, 29, 29).unwrap(),
        [SAMPLE]
    );
}
