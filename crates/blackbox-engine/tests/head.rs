use blackbox_engine::head::Head;
use blackbox_wal::{AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader};
use std::io;

struct MemoryWal(Vec<u8>);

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
    let mut backend = MemoryWal(HEADER.encode().to_vec());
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
    let mut backend = MemoryWal(HEADER.encode().to_vec());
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
fn capacity_rejections_do_not_reach_the_wal() {
    use blackbox_engine::head::HeadError;
    use blackbox_wal::encode_sample;

    let mut backend = MemoryWal(HEADER.encode().to_vec());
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
