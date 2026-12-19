use blackbox_wal::{
    decode_sample, AppendIo, RepairIo, Sample, SeriesId, WalGroup, WalHeader, WAL_HEADER_LEN,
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
