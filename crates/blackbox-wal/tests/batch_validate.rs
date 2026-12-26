use blackbox_wal::{AppendIo, BatchError, RepairIo, Sample, SeriesId, StorageError, WalAppender};
use std::io;

#[derive(Default)]
struct Backend {
    bytes: Vec<u8>,
    syncs: usize,
}

impl RepairIo for Backend {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }

    fn truncate(&mut self, _: u64) -> io::Result<()> {
        unreachable!()
    }

    fn sync(&mut self) -> io::Result<()> {
        self.syncs += 1;
        Ok(())
    }
}

impl AppendIo for Backend {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn empty_wal() -> Backend {
    Backend {
        bytes: b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0".to_vec(),
        syncs: 0,
    }
}

fn entry(series: u32, t_ns: i64) -> (SeriesId, Sample) {
    (SeriesId(series), Sample { t_ns, value: 1.0 })
}

fn rejected(index: usize, series: u32, prev_ns: i64, got_ns: i64) -> Result<(), BatchError> {
    Err(BatchError::Rejected {
        index,
        error: StorageError::OutOfOrderTimestamp {
            series: SeriesId(series),
            prev_ns,
            got_ns,
        },
    })
}

#[test]
fn empty_batch_performs_no_io() {
    let mut backend = empty_wal();
    let mut wal = WalAppender::open(&mut backend).unwrap();
    assert_eq!(wal.append_batch(&[]), Ok(()));
    assert_eq!(wal.confirmed_durable_end(), None);
    drop(wal);
    assert_eq!((backend.bytes.len(), backend.syncs), (16, 0));
}

#[test]
fn backwards_final_sample_rejects_the_whole_batch_without_side_effects() {
    let mut backend = empty_wal();
    let before = backend.bytes.clone();
    let mut wal = WalAppender::open(&mut backend).unwrap();
    let batch = [entry(1, 10), entry(2, 5), entry(1, 20), entry(2, 4)];
    assert_eq!(wal.append_batch(&batch), rejected(3, 2, 5, 4));
    assert_eq!((wal.written_end(), wal.confirmed_durable_end()), (16, None));
    drop(wal);
    assert_eq!((&backend.bytes, backend.syncs), (&before, 0));

    let mut wal = WalAppender::open(&mut backend).unwrap();
    assert_eq!(wal.append_batch(&batch), rejected(3, 2, 5, 4));
    let (series, sample) = entry(1, 1);
    assert_eq!(wal.append(series, sample), Ok(()));
}
