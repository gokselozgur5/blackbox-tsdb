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
