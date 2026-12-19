use blackbox_engine::{
    budget::{BudgetError, DEFAULT_BUFFER_BYTES},
    engine::{Engine, EngineError},
    head::{Head, HeadError},
};
use blackbox_wal::{AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader};
use std::{io, mem::size_of};

const SAMPLE: Sample = Sample {
    t_ns: 29,
    value: 1.25,
};

struct MemoryWal(Vec<u8>);

impl Default for MemoryWal {
    fn default() -> Self {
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
