use blackbox_engine::{
    budget::{BudgetError, DEFAULT_BUFFER_BYTES},
    engine::{Engine, EngineError},
    head::{Head, HeadError},
    seal::{Destination, SealError},
};
use blackbox_wal::{AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader};
use std::{io, mem::size_of};

const SAMPLE: Sample = Sample {
    t_ns: 29,
    value: 1.25,
};

struct MemoryWal(Vec<u8>, bool);

impl Default for MemoryWal {
    fn default() -> Self {
        Self(
            WalHeader {
                flags: 0,
                created_ns: 0,
            }
            .encode()
            .to_vec(),
            false,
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
        if self.1 {
            return Err(io::ErrorKind::Other.into());
        }
        Ok(())
    }
}

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

#[test]
fn default_ceiling_covers_exactly_256_channel_buffers() {
    let samples_per_series = DEFAULT_BUFFER_BYTES / (256 * size_of::<Sample>());
    let observer = Head::new(257, samples_per_series);
    let engine = Engine::new(observer.clone());
    let mut backend = MemoryWal::default();
    let mut wal = WalAppender::open(&mut backend).unwrap();

    for id in 0..256 {
        engine.append(&mut wal, SeriesId(id), SAMPLE).unwrap();
        assert_eq!(
            observer.reserved_buffer_bytes(),
            (id as usize + 1) * samples_per_series * size_of::<Sample>()
        );
    }
    for _ in 0..2 {
        assert!(matches!(
            engine.append(&mut wal, SeriesId(256), SAMPLE),
            Err(EngineError::Append(HeadError::Budget(
                BudgetError::LimitExceeded
            )))
        ));
        assert_eq!(observer.reserved_buffer_bytes(), DEFAULT_BUFFER_BYTES);
    }
    assert!(engine
        .snapshot()
        .unwrap()
        .scan(SeriesId(256), i64::MIN, i64::MAX)
        .unwrap()
        .is_empty());
    drop(engine);
    assert_eq!(observer.reserved_buffer_bytes(), 0);
}

#[test]
fn overflow_is_rejected_before_wal_append() {
    let mut head = Head::with_buffer_limit(1, usize::MAX, usize::MAX);
    let mut backend = MemoryWal::default();
    let header = backend.0.clone();
    let mut wal = WalAppender::open(&mut backend).unwrap();

    assert_eq!(
        head.append(&mut wal, SeriesId(0), SAMPLE),
        Err(HeadError::Budget(BudgetError::SizeOverflow))
    );
    assert_eq!(head.reserved_buffer_bytes(), 0);
    assert_eq!(backend.0, header);
}

#[test]
fn pinned_snapshot_blocks_copy_until_released() {
    let capacity = 2 * size_of::<Sample>();
    let observer = Head::with_buffer_limit(1, 2, capacity);
    let engine = Engine::new(observer.clone());
    let mut backend = MemoryWal::default();
    let mut wal = WalAppender::open(&mut backend).unwrap();

    engine.append(&mut wal, SeriesId(0), SAMPLE).unwrap();
    let pinned = engine.snapshot().unwrap();
    assert!(matches!(
        engine.append(&mut wal, SeriesId(0), SAMPLE),
        Err(EngineError::Append(HeadError::Budget(
            BudgetError::LimitExceeded
        )))
    ));
    assert_eq!(observer.reserved_buffer_bytes(), capacity);
    assert_eq!(pinned.scan(SeriesId(0), 29, 29).unwrap(), [SAMPLE]);

    drop(pinned);
    engine.append(&mut wal, SeriesId(0), SAMPLE).unwrap();
    assert_eq!(observer.reserved_buffer_bytes(), capacity);
    assert_eq!(
        engine
            .snapshot()
            .unwrap()
            .scan(SeriesId(0), 29, 29)
            .unwrap(),
        [SAMPLE, SAMPLE]
    );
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

struct SealStorage<F>(io::Sink, F, usize, bool);

impl<F: FnMut() -> io::Result<()>> blackbox_engine::seal::SealStorage for SealStorage<F> {
    fn destination(&mut self, _: &[u8]) -> io::Result<Destination> {
        self.2 += 1;
        Ok(if self.3 {
            Destination::Identical
        } else {
            Destination::Missing
        })
    }

    fn temporary(&mut self) -> io::Result<&mut dyn io::Write> {
        Ok(&mut self.0)
    }

    fn sync_file(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn rename(&mut self) -> io::Result<()> {
        assert!(!self.3, "retry must reuse the published image");
        self.3 = true;
        Ok(())
    }

    fn sync_directory(&mut self) -> io::Result<()> {
        (self.1)()
    }
}

#[test]
fn seal_rejects_an_image_one_byte_over_the_shared_limit() {
    let mut image = Vec::with_capacity(IMAGE.len() + 1);
    image.extend_from_slice(IMAGE);
    let head_bytes = size_of::<Sample>();
    let observer = Head::with_buffer_limit(1, 1, head_bytes + image.capacity() - 1);
    let engine = Engine::new(observer.clone());
    let series = SeriesId(3);
    let mut backend = MemoryWal::default();
    engine
        .append(
            &mut WalAppender::open(&mut backend).unwrap(),
            series,
            SAMPLE,
        )
        .unwrap();
    let pinned = engine.snapshot().unwrap();
    let mut storage = SealStorage(io::sink(), || Ok(()), 0, false);

    assert!(matches!(
        engine.seal(&mut storage, image),
        Err(EngineError::Budget(BudgetError::LimitExceeded))
    ));
    assert_eq!(storage.2, 0);
    assert_eq!(observer.reserved_buffer_bytes(), head_bytes);
    drop(pinned);
    assert_eq!(observer.reserved_buffer_bytes(), head_bytes);
    assert_eq!(
        engine.snapshot().unwrap().scan(series, 29, 29).unwrap(),
        [SAMPLE]
    );
}

#[test]
fn stalled_publication_keeps_the_source_reserved_until_readers_release_it() {
    let capacity = size_of::<Sample>();
    let limit = capacity + IMAGE.len();
    let mut contender = Head::with_buffer_limit(1, 1, limit);
    let observer = contender.clone();
    let engine = Engine::new(contender.clone());
    let series = SeriesId(3);
    let mut source = MemoryWal::default();
    let mut retry = MemoryWal::default();
    let mut wal = WalAppender::open(&mut retry).unwrap();
    engine
        .append(&mut WalAppender::open(&mut source).unwrap(), series, SAMPLE)
        .unwrap();

    let mut pinned = None;
    let mut fail = true;
    let sync = || {
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    pinned = Some(engine.snapshot().unwrap());
                    for _ in 0..2 {
                        assert_eq!(
                            contender.append(&mut wal, series, SAMPLE),
                            Err(HeadError::Budget(BudgetError::LimitExceeded))
                        );
                        assert_eq!(contender.reserved_buffer_bytes(), limit);
                    }
                })
                .join()
                .unwrap();
        });
        if std::mem::take(&mut fail) {
            return Err(io::Error::other("directory sync failed"));
        }
        Ok(())
    };
    let mut storage = SealStorage(io::sink(), sync, 0, false);
    assert!(matches!(
        engine.seal(&mut storage, IMAGE.to_vec()),
        Err(EngineError::Seal(SealError::DirectorySync(_)))
    ));
    assert_eq!(observer.reserved_buffer_bytes(), capacity);
    assert_eq!(
        engine.snapshot().unwrap().scan(series, 29, 29).unwrap(),
        [SAMPLE]
    );
    engine.seal(&mut storage, IMAGE.to_vec()).unwrap();

    assert_eq!(storage.2, 2);
    assert_eq!(
        engine.snapshot().unwrap().scan(series, 29, 29).unwrap(),
        [SAMPLE]
    );
    let pinned = pinned.unwrap();
    assert_eq!(pinned.scan(series, 29, 29).unwrap(), [SAMPLE]);
    assert_eq!(contender.reserved_buffer_bytes(), capacity);
    drop(pinned);
    assert_eq!(contender.reserved_buffer_bytes(), 0);
    contender.append(&mut wal, series, SAMPLE).unwrap();
    assert_eq!(contender.reserved_buffer_bytes(), capacity);
}

#[test]
fn failed_wal_sync_releases_the_unpublished_buffer() {
    let capacity = size_of::<Sample>();
    let mut head = Head::with_buffer_limit(1, 1, capacity);
    let mut backend = MemoryWal::default();
    let header_len = backend.0.len();
    let series = SeriesId(0);
    backend.1 = true;

    assert!(matches!(
        head.append(
            &mut WalAppender::open(&mut backend).unwrap(),
            series,
            SAMPLE
        ),
        Err(HeadError::Wal(blackbox_wal::AppendError::Io(
            io::ErrorKind::Other
        )))
    ));
    assert_eq!(head.reserved_buffer_bytes(), 0);
    assert!(head.samples(series).is_empty());

    backend.0.truncate(header_len);
    backend.1 = false;
    head.append(
        &mut WalAppender::open(&mut backend).unwrap(),
        series,
        SAMPLE,
    )
    .unwrap();
    assert_eq!(head.reserved_buffer_bytes(), capacity);
    assert_eq!(head.samples(series), [SAMPLE]);
}

#[test]
fn copied_series_remains_charged_in_both_generations_until_snapshot_drops() {
    let capacity = 2 * size_of::<Sample>();
    let observer = Head::with_buffer_limit(1, 2, 2 * capacity);
    let engine = Engine::new(observer.clone());
    let mut backend = MemoryWal::default();
    let mut wal = WalAppender::open(&mut backend).unwrap();
    let series = SeriesId(0);

    engine.append(&mut wal, series, SAMPLE).unwrap();
    let pinned = engine.snapshot().unwrap();
    assert_eq!(observer.reserved_buffer_bytes(), capacity);
    engine.append(&mut wal, series, SAMPLE).unwrap();
    assert_eq!(observer.reserved_buffer_bytes(), 2 * capacity);
    assert_eq!(pinned.scan(series, 29, 29).unwrap(), [SAMPLE]);

    drop(pinned);
    assert_eq!(observer.reserved_buffer_bytes(), capacity);
}

#[test]
fn full_sparse_head_seals_after_pinned_reader_releases() {
    let capacity = 4096 * size_of::<Sample>();
    let observer = Head::with_buffer_limit(1, 4096, capacity);
    let engine = Engine::new(observer.clone());
    let series = SeriesId(3);
    let mut backend = MemoryWal::default();
    engine
        .append(
            &mut WalAppender::open(&mut backend).unwrap(),
            series,
            SAMPLE,
        )
        .unwrap();
    assert_eq!(observer.reserved_buffer_bytes(), capacity);
    let pinned = engine.snapshot().unwrap();
    let mut storage = SealStorage(io::sink(), || Ok(()), 0, false);
    assert!(matches!(
        engine.seal(&mut storage, IMAGE.to_vec()),
        Err(EngineError::Budget(BudgetError::LimitExceeded))
    ));
    assert_eq!(storage.2, 0);
    assert_eq!(observer.reserved_buffer_bytes(), capacity);
    assert_eq!(pinned.scan(series, 29, 29).unwrap(), [SAMPLE]);

    drop(pinned);
    engine.seal(&mut storage, IMAGE.to_vec()).unwrap();
    assert_eq!(storage.2, 1);
    assert_eq!(observer.reserved_buffer_bytes(), 0);
    assert_eq!(
        engine.snapshot().unwrap().scan(series, 29, 29).unwrap(),
        [SAMPLE]
    );
}

#[test]
fn compacted_head_survives_directory_sync_failure_and_retry() {
    let observer = Head::with_buffer_limit(1, 4096, 4096 * size_of::<Sample>());
    let engine = Engine::new(observer.clone());
    let series = SeriesId(3);
    let mut backend = MemoryWal::default();
    engine
        .append(
            &mut WalAppender::open(&mut backend).unwrap(),
            series,
            SAMPLE,
        )
        .unwrap();
    let wal_bytes = backend.0.clone();
    let mut fail = true;
    let sync = || {
        assert_eq!(
            observer.reserved_buffer_bytes(),
            size_of::<Sample>() + IMAGE.len()
        );
        if std::mem::take(&mut fail) {
            return Err(io::Error::other("directory sync failed"));
        }
        Ok(())
    };
    let mut storage = SealStorage(io::sink(), sync, 0, false);
    assert!(matches!(
        engine.seal(&mut storage, IMAGE.to_vec()),
        Err(EngineError::Seal(SealError::DirectorySync(_)))
    ));
    assert_eq!(observer.reserved_buffer_bytes(), size_of::<Sample>());
    assert_eq!(backend.0, wal_bytes);
    let pinned = engine.snapshot().unwrap();
    assert_eq!(pinned.scan(series, 29, 29).unwrap(), [SAMPLE]);

    engine.seal(&mut storage, IMAGE.to_vec()).unwrap();
    assert_eq!(storage.2, 2);
    assert_eq!(backend.0, wal_bytes);
    assert_eq!(
        engine.snapshot().unwrap().scan(series, 29, 29).unwrap(),
        [SAMPLE]
    );
    assert_eq!(pinned.scan(series, 29, 29).unwrap(), [SAMPLE]);
    assert_eq!(observer.reserved_buffer_bytes(), size_of::<Sample>());
    drop(pinned);
    assert_eq!(observer.reserved_buffer_bytes(), 0);
}
