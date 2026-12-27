use std::{
    fs::{self, OpenOptions},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use blackbox_wal::{ChannelKey, LockedWal, SeriesCatalog, SeriesId};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("blackbox-catalog-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("cannot create catalog fixture: {error}"),
            }
        }
    }
    fn lock(&self) -> LockedWal {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.0.join("catalog"))
            .unwrap();
        LockedWal::lock(file).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn key(name: &str) -> ChannelKey {
    ChannelKey::new(name, &[]).unwrap()
}

#[test]
fn recovers_original_keys_and_allocates_above_the_persisted_high_water_mark() {
    let fixture = Fixture::new();
    let tagged = ChannelKey::new("sıcaklık", &[("zone", "east"), ("", "")]).unwrap();
    {
        let mut file = fixture.lock();
        let mut catalog = SeriesCatalog::open(&mut file).unwrap();
        assert_eq!(catalog.register(key("")).unwrap(), SeriesId(0));
        assert_eq!(catalog.register(tagged.clone()).unwrap(), SeriesId(1));
    }

    let mut file = fixture.lock();
    let mut catalog = SeriesCatalog::open(&mut file).unwrap();
    assert_eq!(catalog.get(&key("")), Some(SeriesId(0)));
    assert_eq!(catalog.get(&tagged), Some(SeriesId(1)));
    assert_eq!(catalog.register(tagged).unwrap(), SeriesId(1));
    assert_eq!(catalog.register(key("pressure")).unwrap(), SeriesId(2));
}

const HEADER: &[u8] = b"BCAT\x01\x00";

fn frame(id: u32, payload: &[u8]) -> Vec<u8> {
    blackbox_wal::WalFrame {
        series: SeriesId(id),
        t_ns: 0,
        payload,
    }
    .encode(0)
    .unwrap()
}

fn assert_rejected(bytes: &[u8], expected: blackbox_wal::CatalogError) {
    let fixture = Fixture::new();
    let path = fixture.0.join("catalog");
    fs::write(&path, bytes).unwrap();
    {
        let mut file = fixture.lock();
        assert_eq!(SeriesCatalog::open(&mut file).err(), Some(expected));
    }
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn rejects_conflicts_in_both_mapping_directions() {
    let first = frame(7, b"\x01\x00a\x00\x00");
    for (id, payload) in [(7, b"\x01\x00b\x00\x00"), (8, b"\x01\x00a\x00\x00")] {
        let second = frame(id, payload);
        assert_rejected(
            &[HEADER, &first, &second].concat(),
            blackbox_wal::CatalogError::Conflict {
                offset: (HEADER.len() + first.len()) as u64,
                id: SeriesId(id),
            },
        );
    }
}

#[test]
fn rejects_truncated_frames_and_malformed_key_lengths() {
    use blackbox_wal::{CatalogError, StorageError};

    let record = frame(7, b"\x01\x00a\x00\x00");
    let offset = HEADER.len() as u64;
    assert_rejected(
        &[HEADER, &record[..record.len() - 1]].concat(),
        CatalogError::Frame(StorageError::BoundsViolation {
            offset,
            len: record.len(),
        }),
    );
    for payload in [
        b"\xff\xff".as_slice(),
        b"\x00\x00\xff\xff",
        b"\x00\x00\x00\x00extra",
        b"\x01\x00\xff\x00\x00",
        b"\x00\x00\x02\x00\x00\x00\x00\x00\x00\x00\x00\x00",
    ] {
        assert_rejected(
            &[HEADER, &frame(7, payload)].concat(),
            CatalogError::InvalidKey { offset },
        );
    }
}

#[test]
fn rejects_partial_headers_and_unknown_versions() {
    use blackbox_wal::CatalogError;

    assert_rejected(&HEADER[..HEADER.len() - 1], CatalogError::InvalidHeader);
    assert_rejected(b"BCAT\x02\x00", CatalogError::UnsupportedVersion(2));
}

#[test]
fn sparse_history_preserves_the_final_identifier_and_exhaustion() {
    use blackbox_wal::CatalogError;

    let fixture = Fixture::new();
    let sparse = frame(u32::MAX - 1, b"\x01\x00a\x00\x00");
    fs::write(fixture.0.join("catalog"), [HEADER, &sparse].concat()).unwrap();
    {
        let mut file = fixture.lock();
        let mut catalog = SeriesCatalog::open(&mut file).unwrap();
        assert_eq!(catalog.get(&key("a")), Some(SeriesId(u32::MAX - 1)));
        assert_eq!(catalog.register(key("last")).unwrap(), SeriesId(u32::MAX));
    }
    let mut file = fixture.lock();
    let mut catalog = SeriesCatalog::open(&mut file).unwrap();
    assert_eq!(catalog.register(key("new")), Err(CatalogError::Exhausted));
    assert_eq!(catalog.register(key("last")).unwrap(), SeriesId(u32::MAX));
}

#[test]
fn oversized_key_does_not_consume_an_identifier_or_poison_the_session() {
    use blackbox_wal::{CatalogError, StorageError};

    let fixture = Fixture::new();
    let mut file = fixture.lock();
    let mut catalog = SeriesCatalog::open(&mut file).unwrap();
    let oversized = key(&"x".repeat(usize::from(u16::MAX) - 3));
    assert!(matches!(
        catalog.register(oversized),
        Err(CatalogError::Frame(StorageError::BoundsViolation { .. }))
    ));
    assert_eq!(catalog.register(key("valid")).unwrap(), SeriesId(0));
}

struct SyncFailure {
    bytes: Vec<u8>,
    fail: bool,
}

impl blackbox_wal::RepairIo for SyncFailure {
    fn read_snapshot(&mut self) -> std::io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }

    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        self.bytes.truncate(usize::try_from(len).unwrap());
        Ok(())
    }

    fn sync(&mut self) -> std::io::Result<()> {
        if self.fail {
            return Err(std::io::ErrorKind::Other.into());
        }
        Ok(())
    }
}

impl blackbox_wal::AppendIo for SyncFailure {
    fn write_at_end(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        self.fail = true;
        Ok(bytes.len())
    }
}

#[test]
fn failed_sync_hides_the_new_mapping_and_requires_reopen() {
    use blackbox_wal::CatalogError;

    let mut backend = SyncFailure {
        bytes: HEADER.to_vec(),
        fail: false,
    };
    {
        let mut catalog = SeriesCatalog::open(&mut backend).unwrap();
        assert_eq!(
            catalog.register(key("uncertain")),
            Err(CatalogError::Io(std::io::ErrorKind::Other)),
        );
        assert_eq!(catalog.get(&key("uncertain")), None);
        assert_eq!(catalog.register(key("retry")), Err(CatalogError::Poisoned));
    }

    assert_eq!(
        SeriesCatalog::open(&mut backend).err(),
        Some(CatalogError::Io(std::io::ErrorKind::Other))
    );
    backend.fail = false;
    let recovered = SeriesCatalog::open(&mut backend).unwrap();
    assert_eq!(recovered.get(&key("uncertain")), Some(SeriesId(0)));
    assert_eq!(recovered.get(&key("retry")), None);
}

#[test]
fn check_reports_a_key_that_cannot_be_stored_without_writing() {
    use blackbox_wal::{CatalogError, StorageError};

    let fixture = Fixture::new();
    let mut file = fixture.lock();
    let mut catalog = SeriesCatalog::open(&mut file).unwrap();
    let largest = key(&"x".repeat(65_531));
    assert_eq!(catalog.check(&largest), Ok(()));
    assert!(matches!(
        catalog.check(&key(&"x".repeat(65_532))),
        Err(CatalogError::Frame(StorageError::BoundsViolation { .. }))
    ));
    assert_eq!(catalog.get(&largest), None);
    assert_eq!(catalog.register(key("valid")), Ok(SeriesId(0)));
}
