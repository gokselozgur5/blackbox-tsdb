use blackbox_wal::{
    decode_sample, AppendError, AppendIo, GroupError, RepairIo, Sample, SeriesId, WalAppender,
    WalGroup, WalHeader, WAL_HEADER_LEN,
};
use std::{
    io,
    num::{NonZeroU64, NonZeroUsize},
};

#[derive(Default)]
struct MemoryWal {
    bytes: Vec<u8>,
    durable_len: usize,
    syncs: usize,
    fail_sync_at: Option<usize>,
}

impl MemoryWal {
    fn new() -> Self {
        let bytes = WalHeader {
            flags: 0,
            created_ns: 0,
        }
        .encode()
        .to_vec();
        Self {
            durable_len: bytes.len(),
            bytes,
            ..Self::default()
        }
    }
}

impl RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.bytes.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        self.syncs += 1;
        if self.fail_sync_at == Some(self.syncs) {
            return Err(io::ErrorKind::Other.into());
        }
        self.durable_len = self.bytes.len();
        Ok(())
    }
}

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn open(wal: &mut MemoryWal) -> WalGroup<'_, MemoryWal> {
    WalGroup::open(
        wal,
        NonZeroUsize::new(2).unwrap(),
        NonZeroU64::new(10).unwrap(),
    )
    .unwrap()
}

const SERIES: SeriesId = SeriesId(7);
const SAMPLE: Sample = Sample {
    t_ns: 42,
    value: -0.0,
};

#[test]
fn burst_shares_one_sync_and_idle_poll_flushes_at_the_first_deadline() {
    let mut wal = MemoryWal::new();
    {
        let mut group = open(&mut wal);
        let first = group.enqueue(100, SERIES, SAMPLE).unwrap();
        let second = group.enqueue(109, SERIES, SAMPLE).unwrap();
        assert!(!group.poll(109).unwrap());
        assert_eq!(first.outcome(), None);
        assert_eq!(group.durable_end(), WAL_HEADER_LEN);
        assert!(group.poll(110).unwrap());
        assert_eq!(first.outcome(), Some(&Ok(())));
        assert_eq!(second.outcome(), Some(&Ok(())));
        assert!(!group.poll(111).unwrap());
    }
    assert_eq!(wal.syncs, 1);
    let mut offset = WAL_HEADER_LEN;
    for _ in 0..2 {
        let (series, sample, size) = decode_sample(&wal.bytes[offset..], offset as u64).unwrap();
        assert_eq!((series, sample.t_ns), (SERIES, SAMPLE.t_ns));
        assert_eq!(sample.value.to_bits(), SAMPLE.value.to_bits());
        offset += size;
    }
    assert_eq!(offset, wal.durable_len);
}

#[test]
fn failed_sync_reaches_every_ticket_and_preserves_the_acknowledged_prefix() {
    let mut wal = MemoryWal::new();
    WalAppender::open(&mut wal)
        .unwrap()
        .append(SERIES, SAMPLE)
        .unwrap();
    let prefix = wal.bytes.clone();
    wal.fail_sync_at = Some(2);
    {
        let mut group = open(&mut wal);
        let first = group.enqueue(0, SERIES, SAMPLE).unwrap();
        let second = group.enqueue(1, SERIES, SAMPLE).unwrap();
        let failure = GroupError::Append(AppendError::Io(io::ErrorKind::Other).into());
        assert_eq!(group.poll(10), Err(failure.clone()));
        assert_eq!(first.outcome(), Some(&Err(failure.clone())));
        assert_eq!(second.outcome(), Some(&Err(failure)));
        assert_eq!(group.durable_end(), prefix.len());
        assert!(!group.poll(11).unwrap());
        assert_eq!(
            group.enqueue(11, SERIES, SAMPLE).unwrap_err(),
            GroupError::Append(AppendError::Poisoned.into())
        );
    }
    assert_eq!(wal.syncs, 2);
    assert!(wal.bytes.len() > wal.durable_len);
    wal.bytes.truncate(wal.durable_len);
    assert_eq!(wal.bytes, prefix);
    WalAppender::open(&mut wal).unwrap();
}
