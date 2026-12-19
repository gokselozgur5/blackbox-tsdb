use blackbox_engine::head::Head;
use blackbox_wal::{AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader};
use std::io;

struct MemoryWal(Vec<u8>, bool);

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

const HEADER: WalHeader = WalHeader {
    flags: 0,
    created_ns: 0,
};
const A: SeriesId = SeriesId(1);
const B: SeriesId = SeriesId(2);

fn sample(t_ns: i64) -> Sample {
    Sample { t_ns, value: -0.0 }
}

#[test]
fn interleaved_writes_advance_independent_frontiers() {
    let mut backend = MemoryWal(HEADER.encode().to_vec(), false);
    let mut wal = WalAppender::open(&mut backend).unwrap();
    let mut head = Head::new(2, 3);
    for (series, t_ns) in [(A, 10), (B, i64::MIN), (A, i64::MAX), (B, -1), (B, -1)] {
        head.append(&mut wal, series, sample(t_ns)).unwrap();
    }
    assert_eq!(head.samples(A), [sample(10), sample(i64::MAX)]);
    assert_eq!(head.samples(B), [sample(i64::MIN), sample(-1), sample(-1)]);
}

#[test]
fn reversal_is_invisible_to_head_and_wal() {
    use blackbox_engine::head::HeadError;
    use blackbox_wal::{encode_sample, AppendError, StorageError};

    let mut expected = HEADER.encode().to_vec();
    expected.extend(encode_sample(A, sample(10), expected.len() as u64).unwrap());
    let mut backend = MemoryWal(HEADER.encode().to_vec(), false);
    let mut head = Head::new(1, 2);
    {
        let mut wal = WalAppender::open(&mut backend).unwrap();
        head.append(&mut wal, A, sample(10)).unwrap();
        assert_eq!(
            head.append(&mut wal, A, sample(9)),
            Err(HeadError::Wal(AppendError::Storage(
                StorageError::OutOfOrderTimestamp {
                    series: A,
                    prev_ns: 10,
                    got_ns: 9,
                },
            )))
        );
    }
    assert_eq!(head.samples(A), [sample(10)]);
    assert_eq!(backend.0, expected);
}

#[test]
fn reversal_after_wal_rotation_is_invisible_to_head_and_wal() {
    use blackbox_engine::head::HeadError;
    use blackbox_wal::{AppendError, StorageError};

    let header = HEADER.encode().to_vec();
    let mut first = MemoryWal(header.clone(), false);
    let mut second = MemoryWal(header.clone(), false);
    let mut head = Head::new(1, 2);
    head.append(&mut WalAppender::open(&mut first).unwrap(), A, sample(10))
        .unwrap();

    {
        let mut wal = WalAppender::open(&mut second).unwrap();
        assert_eq!(
            head.append(&mut wal, A, sample(9)),
            Err(HeadError::Wal(AppendError::Storage(
                StorageError::OutOfOrderTimestamp {
                    series: A,
                    prev_ns: 10,
                    got_ns: 9,
                },
            )))
        );
    }
    assert_eq!(second.0, header);
    assert_eq!(head.samples(A), [sample(10)]);
}

#[test]
fn capacity_rejections_do_not_reach_the_wal() {
    use blackbox_engine::head::HeadError;
    use blackbox_wal::encode_sample;

    let mut backend = MemoryWal(HEADER.encode().to_vec(), false);
    let mut head = Head::new(1, 1);
    {
        let mut wal = WalAppender::open(&mut backend).unwrap();
        assert_eq!(
            Head::new(1, 0).append(&mut wal, A, sample(100)),
            Err(HeadError::SeriesFull)
        );
        assert_eq!(
            Head::new(0, 1).append(&mut wal, A, sample(100)),
            Err(HeadError::TooManySeries)
        );
        head.append(&mut wal, A, sample(1)).unwrap();
        assert_eq!(
            head.append(&mut wal, A, sample(2)),
            Err(HeadError::SeriesFull)
        );
        assert_eq!(
            head.append(&mut wal, B, sample(2)),
            Err(HeadError::TooManySeries)
        );
    }
    let mut expected = HEADER.encode().to_vec();
    expected.extend(encode_sample(A, sample(1), expected.len() as u64).unwrap());
    assert_eq!(backend.0, expected);
    assert_eq!(head.samples(A), [sample(1)]);
    assert!(head.samples(B).is_empty());
}

#[test]
fn failed_sync_preserves_head_and_allows_retry_after_reopen() {
    use blackbox_engine::head::HeadError;
    use blackbox_wal::AppendError;

    let mut backend = MemoryWal(HEADER.encode().to_vec(), false);
    let mut head = Head::new(2, 1);
    head.append(&mut WalAppender::open(&mut backend).unwrap(), A, sample(10))
        .unwrap();
    let durable = backend.0.clone();
    let pending = Sample {
        t_ns: -1,
        value: f64::from_bits(0x7ff8_0000_0000_0001),
    };
    backend.1 = true;
    {
        let mut wal = WalAppender::open(&mut backend).unwrap();
        assert_eq!(
            head.append(&mut wal, B, pending),
            Err(HeadError::Wal(AppendError::Io(io::ErrorKind::Other)))
        );
    }
    assert_eq!(head.samples(A), [sample(10)]);
    assert!(head.samples(B).is_empty());
    assert!(backend.0.len() > durable.len());
    backend.0.truncate(durable.len());
    backend.1 = false;
    head.append(&mut WalAppender::open(&mut backend).unwrap(), B, pending)
        .unwrap();
    let stored = head.samples(B)[0];
    assert_eq!(stored.t_ns, pending.t_ns);
    assert_eq!(stored.value.to_bits(), pending.value.to_bits());
    assert_eq!(&backend.0[..durable.len()], durable.as_slice());
    assert_eq!(
        &backend.0[durable.len()..],
        b"\x62\xd6\xa9\x61\x08\x00\x02\x00\x00\x00\xff\xff\xff\xff\xff\xff\xff\xff\x01\x00\x00\x00\x00\x00\xf8\x7f"
    );
}
