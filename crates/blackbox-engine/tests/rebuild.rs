use blackbox_engine::{
    engine::{Engine, EngineError},
    head::{Head, HeadError},
};
use blackbox_segment::{
    blocks::{encode_block, Sample as BlockSample, SeriesId as BlockSeries},
    directory::DirectoryEntry,
};
use blackbox_wal::{
    crc32c, AppendError, AppendIo, RepairIo, Sample, SeriesId, StorageError, WalAppender, WalHeader,
};
use std::io;

struct MemoryWal(Vec<u8>);

impl MemoryWal {
    fn new() -> Self {
        let header = WalHeader {
            flags: 0,
            created_ns: 0,
        };
        Self(header.encode().to_vec())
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

/// Builds a segment holding one block for one series.
fn image(series: u32, t_ns: i64) -> Vec<u8> {
    let series_id = BlockSeries(series);
    let block = encode_block(series_id, &[BlockSample { t_ns, value: 1.0 }]).unwrap();
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend(t_ns.to_le_bytes());
    bytes.extend(t_ns.to_le_bytes());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let entry = DirectoryEntry {
        series_id,
        sample_count: 1,
        min_t_ns: t_ns,
        max_t_ns: t_ns,
        offset: bytes.len() as u32,
        len: block.len() as u32,
    };
    bytes.extend(block);
    let offset = bytes.len() as u64;
    let index = entry.to_bytes();
    bytes.extend(index);
    bytes.extend(offset.to_le_bytes());
    bytes.extend(crc32c(&index).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

#[test]
fn sealed_series_count_toward_the_series_limit() {
    let sealed = [image(1, 100), image(1, 40), image(2, 7)];
    assert!(Head::new(2, 4).restored(&sealed).is_ok());
    assert_eq!(
        Head::new(1, 4).restored(&sealed).err(),
        Some(blackbox_engine::head::RestoreError::Head(
            HeadError::TooManySeries
        ))
    );
}

fn sample(t_ns: i64) -> Sample {
    Sample { t_ns, value: 1.0 }
}

#[test]
fn replayed_records_become_head_samples() {
    let mut log = MemoryWal::new();
    let mut appender = WalAppender::open(&mut log).unwrap();
    appender.append(SeriesId(2), sample(50)).unwrap();
    let head = Head::new(2, 4).replayed(&log.0).unwrap();
    assert_eq!(head.samples(SeriesId(2)), [sample(50)]);
}

fn backwards(series: u32, prev_ns: i64, got_ns: i64) -> StorageError {
    StorageError::OutOfOrderTimestamp {
        series: SeriesId(series),
        prev_ns,
        got_ns,
    }
}

#[test]
fn reopen_keeps_sealed_and_logged_frontiers_per_series() {
    let mut log = MemoryWal::new();
    let mut appender = WalAppender::open(&mut log).unwrap();
    appender.append(SeriesId(2), sample(50)).unwrap();
    let logged = log.0.clone();
    let engine = Engine::reopen(Head::new(2, 4), vec![image(1, 100)], &logged).unwrap();
    let mut wal = WalAppender::open(&mut log).unwrap();
    for (series, last_ns, next_ns) in [(1, 100, 100), (2, 50, 51)] {
        let error = engine.append(&mut wal, SeriesId(series), sample(last_ns - 1));
        let expected = AppendError::Storage(backwards(series, last_ns, last_ns - 1));
        assert!(
            matches!(&error, Err(EngineError::Append(HeadError::Wal(e))) if *e == expected),
            "{error:?}"
        );
        engine
            .append(&mut wal, SeriesId(series), sample(next_ns))
            .unwrap();
    }
    let view = engine.snapshot().unwrap();
    let scan = |series| view.scan(SeriesId(series), i64::MIN, i64::MAX).unwrap();
    assert_eq!(scan(1), [sample(100), sample(100)]);
    assert_eq!(scan(2), [sample(50), sample(51)]);
}
