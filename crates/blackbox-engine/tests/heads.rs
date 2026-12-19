use blackbox_engine::{
    engine::Engine,
    head::Head,
    seal::{Destination, SealStorage},
};
use blackbox_wal::{AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader};
use std::io;

const SERIES: SeriesId = SeriesId(3);
const BOUNDARY: Sample = Sample {
    t_ns: 29,
    value: 1.25,
};

struct MemoryWal(Vec<u8>);

impl MemoryWal {
    fn new() -> Self {
        Self(
            WalHeader {
                flags: 0,
                created_ns: 0,
            }
            .encode()
            .to_vec(),
        )
    }
}

impl RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

const IMAGE: &[u8] = b"\
    \x42\x53\x45\x47\x01\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\
    \x1d\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x1d\x57\xda\xe6\
    \xa1\x12\x5b\xea\x03\x00\x00\x00\x01\x00\x00\x00\xa0\x00\x00\x00\
    \x40\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x1d\x3f\xf4\x00\x00\
    \x00\x00\x00\x00\x03\x00\x00\x00\x01\x00\x00\x00\x1d\x00\x00\x00\
    \x00\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\x20\x00\x00\x00\
    \x24\x00\x00\x00\x44\x00\x00\x00\x00\x00\x00\x00\xc5\xb2\x83\x79\
    \x47\x45\x53\x42";

struct Storage<F> {
    staged: Vec<u8>,
    published: Option<Vec<u8>>,
    sync_directory: F,
}

impl<F: FnMut() -> io::Result<()>> SealStorage for Storage<F> {
    fn destination(&mut self, expected: &[u8]) -> io::Result<Destination> {
        Ok(match self.published.as_deref() {
            None => Destination::Missing,
            Some(bytes) if bytes == expected => Destination::Identical,
            Some(_) => Destination::Different,
        })
    }

    fn temporary(&mut self) -> io::Result<&mut dyn io::Write> {
        self.staged.clear();
        Ok(&mut self.staged)
    }

    fn sync_file(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn rename(&mut self) -> io::Result<()> {
        self.published = Some(std::mem::take(&mut self.staged));
        Ok(())
    }

    fn sync_directory(&mut self) -> io::Result<()> {
        (self.sync_directory)()
    }
}

#[test]
fn snapshots_preserve_boundary_duplicates_across_concurrent_seal() {
    use std::{sync::mpsc::channel, thread, time::Duration};

    let engine = Engine::new(Head::new(1, 1));
    let mut backend = MemoryWal::new();
    let mut wal = WalAppender::open(&mut backend).unwrap();
    let mut first = Storage {
        staged: vec![],
        published: None,
        sync_directory: || Ok(()),
    };
    engine.append(&mut wal, SERIES, BOUNDARY).unwrap();
    engine.seal(&mut first, IMAGE.to_vec()).unwrap();
    engine.append(&mut wal, SERIES, BOUNDARY).unwrap();
    let reference = vec![BOUNDARY, BOUNDARY];

    let pinned = thread::scope(|scope| {
        let (visible, published) = channel();
        let (resume, proceed) = channel();
        let engine = &engine;
        let worker = scope.spawn(move || {
            let mut second = Storage {
                staged: vec![],
                published: None,
                sync_directory: move || {
                    visible.send(()).unwrap();
                    proceed.recv_timeout(Duration::from_secs(10)).unwrap();
                    Ok(())
                },
            };
            engine.seal(&mut second, IMAGE.to_vec()).unwrap();
        });
        published.recv_timeout(Duration::from_secs(10)).unwrap();
        let pinned = engine.snapshot().unwrap();
        resume.send(()).unwrap();
        worker.join().unwrap();
        pinned
    });

    let tail = Sample {
        t_ns: 30,
        value: -0.0,
    };
    engine.append(&mut wal, SERIES, tail).unwrap();
    let current = engine.snapshot().unwrap();
    assert_eq!(pinned.scan(SERIES, 28, 30).unwrap(), reference);
    assert_eq!(current.scan(SERIES, 29, 29).unwrap(), reference);
    let mut extended = reference;
    extended.push(tail);
    assert_eq!(current.scan(SERIES, 28, 30).unwrap(), extended);
    assert_eq!(first.published.as_deref(), Some(IMAGE));
}

#[test]
fn failed_publication_leaves_the_head_visible_and_retries_without_replay() {
    use blackbox_engine::{engine::EngineError, seal::SealError};

    let engine = Engine::new(Head::new(1, 1));
    let mut backend = MemoryWal::new();
    engine
        .append(
            &mut WalAppender::open(&mut backend).unwrap(),
            SERIES,
            BOUNDARY,
        )
        .unwrap();
    let mut fail = true;
    let mut storage = Storage {
        staged: vec![],
        published: None,
        sync_directory: || {
            if std::mem::take(&mut fail) {
                return Err(io::Error::other("directory sync failed"));
            }
            Ok(())
        },
    };
    assert!(matches!(
        engine.seal(&mut storage, IMAGE.to_vec()),
        Err(EngineError::Seal(SealError::DirectorySync(_)))
    ));
    assert_eq!(storage.published.as_deref(), Some(IMAGE));
    let before_retry = engine.snapshot().unwrap();
    assert_eq!(before_retry.scan(SERIES, 29, 29).unwrap(), [BOUNDARY]);

    engine.seal(&mut storage, IMAGE.to_vec()).unwrap();
    let mut rotated = MemoryWal::new();
    let mut wal = WalAppender::open(&mut rotated).unwrap();
    let earlier = Sample {
        t_ns: 28,
        ..BOUNDARY
    };
    assert!(matches!(
        engine.append(&mut wal, SERIES, earlier),
        Err(EngineError::Append(_))
    ));
    engine.append(&mut wal, SERIES, BOUNDARY).unwrap();
    assert_eq!(before_retry.scan(SERIES, 29, 29).unwrap(), [BOUNDARY]);
    let current = engine.snapshot().unwrap();
    assert_eq!(current.scan(SERIES, 29, 29).unwrap(), [BOUNDARY, BOUNDARY]);
}

#[test]
fn mismatched_image_leaves_acknowledged_values_and_storage_untouched() {
    use blackbox_engine::{engine::EngineError, snapshot::ScanError};

    let engine = Engine::new(Head::default());
    let mut backend = MemoryWal::new();
    let mut wal = WalAppender::open(&mut backend).unwrap();
    let actual = Sample {
        value: f64::from_bits(BOUNDARY.value.to_bits() + 1),
        ..BOUNDARY
    };
    engine.append(&mut wal, SERIES, actual).unwrap();
    let mut storage = Storage {
        staged: vec![],
        published: None,
        sync_directory: || panic!("unexpected directory sync"),
    };

    assert!(matches!(
        engine.seal(&mut storage, IMAGE.to_vec()),
        Err(EngineError::HeadMismatch)
    ));
    assert!(storage.published.is_none());
    assert!(storage.staged.is_empty());
    let snapshot = engine.snapshot().unwrap();
    assert_eq!(snapshot.scan(SERIES, 29, 29).unwrap(), [actual]);
    assert!(snapshot.scan(SeriesId(4), 29, 29).unwrap().is_empty());
    assert!(matches!(
        snapshot.scan(SERIES, 30, 29),
        Err(ScanError::Range(_))
    ));
}
