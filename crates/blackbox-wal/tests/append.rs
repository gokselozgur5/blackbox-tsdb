use blackbox_wal::{
    decode_sample, AppendError, AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader,
    WAL_HEADER_LEN,
};
use std::{collections::VecDeque, io};

#[derive(Default)]
struct MemoryWal {
    bytes: Vec<u8>,
    durable_len: usize,
    events: Vec<&'static str>,
    writes: VecDeque<io::Result<usize>>,
    fail_sync: bool,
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
        self.events.push("sync");
        if self.fail_sync {
            return Err(io::ErrorKind::Other.into());
        }
        self.durable_len = self.bytes.len();
        Ok(())
    }
}

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.events.push("write");
        let len = self.writes.pop_front().unwrap_or(Ok(bytes.len()))?;
        self.bytes.extend_from_slice(&bytes[..len]);
        Ok(len)
    }
}

const SERIES: SeriesId = SeriesId(7);
const SAMPLE: Sample = Sample {
    t_ns: 42,
    value: -0.0,
};
const HEADER: WalHeader = WalHeader {
    flags: 0,
    created_ns: 0,
};

impl MemoryWal {
    fn new() -> Self {
        Self {
            bytes: HEADER.encode().to_vec(),
            durable_len: WAL_HEADER_LEN,
            ..Self::default()
        }
    }
}

#[test]
fn short_writes_finish_before_sync_and_acknowledgement() {
    let mut wal = MemoryWal::new();
    wal.writes
        .extend([Err(io::ErrorKind::Interrupted.into()), Ok(3), Ok(5)]);
    WalAppender::open(&mut wal)
        .unwrap()
        .append(SERIES, SAMPLE)
        .unwrap();

    assert_eq!(wal.events, ["write", "write", "write", "write", "sync"]);
    assert_eq!(wal.durable_len, wal.bytes.len());
    let records = &wal.bytes[WAL_HEADER_LEN..];
    let (series, sample, consumed) = decode_sample(records, WAL_HEADER_LEN as u64).unwrap();
    assert_eq!(series, SERIES);
    assert_eq!(sample.t_ns, SAMPLE.t_ns);
    assert_eq!(sample.value.to_bits(), SAMPLE.value.to_bits());
    assert_eq!(consumed, records.len());
}

#[test]
fn partial_write_failure_requires_tail_repair() {
    use blackbox_wal::plan_repair;

    for (failure, kind) in [
        (Ok(0), io::ErrorKind::WriteZero),
        (
            Err(io::ErrorKind::BrokenPipe.into()),
            io::ErrorKind::BrokenPipe,
        ),
    ] {
        let mut wal = MemoryWal::new();
        wal.writes.extend([Ok(7), failure]);
        {
            let mut appender = WalAppender::open(&mut wal).unwrap();
            assert_eq!(appender.append(SERIES, SAMPLE), Err(AppendError::Io(kind)));
            assert_eq!(appender.append(SERIES, SAMPLE), Err(AppendError::Poisoned));
        }
        assert_eq!(wal.events, ["write", "write"]);
        assert_eq!(wal.bytes.len(), WAL_HEADER_LEN + 7);
        assert!(matches!(
            WalAppender::open(&mut wal),
            Err(AppendError::Storage(
                blackbox_wal::StorageError::BoundsViolation { .. }
            ))
        ));
        assert_eq!(
            plan_repair(&mut wal).unwrap().apply().unwrap(),
            HEADER.encode()
        );
        WalAppender::open(&mut wal)
            .unwrap()
            .append(SERIES, SAMPLE)
            .unwrap();
    }
}

#[test]
fn power_loss_after_failed_sync_keeps_the_acknowledged_prefix() {
    let mut wal = MemoryWal::new();
    WalAppender::open(&mut wal)
        .unwrap()
        .append(SERIES, SAMPLE)
        .unwrap();
    let prefix = wal.bytes.clone();
    let unsynced = Sample {
        t_ns: 100,
        value: 1.0,
    };
    wal.events.clear();
    wal.fail_sync = true;
    {
        let mut appender = WalAppender::open(&mut wal).unwrap();
        assert_eq!(
            appender.append(SERIES, unsynced),
            Err(AppendError::Io(io::ErrorKind::Other))
        );
        assert_eq!(
            appender.append(SERIES, unsynced),
            Err(AppendError::Poisoned)
        );
    }
    assert_eq!(wal.events, ["write", "sync"]);
    assert!(wal.bytes.len() > wal.durable_len);

    wal.bytes.truncate(wal.durable_len);
    assert_eq!(wal.bytes, prefix);
    wal.fail_sync = false;
    WalAppender::open(&mut wal)
        .unwrap()
        .append(SERIES, SAMPLE)
        .unwrap();
}
