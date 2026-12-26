use blackbox_wal::{
    decode_sample, AppendError, AppendIo, GroupError, RepairIo, Sample, SeriesId, WalGroup,
    WalHeader, WAL_HEADER_LEN,
};
use std::{io, num::NonZeroU64, num::NonZeroUsize};

// Only synced bytes survive a reopen.
struct Disk {
    bytes: Vec<u8>,
    durable: Vec<u8>,
    syncs: usize,
    fail_sync_at: usize,
}

impl RepairIo for Disk {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }
    fn truncate(&mut self, _: u64) -> io::Result<()> {
        unreachable!("a group session never truncates")
    }
    fn sync(&mut self) -> io::Result<()> {
        self.syncs += 1;
        if self.syncs == self.fail_sync_at {
            return Err(io::ErrorKind::Other.into());
        }
        self.durable.clone_from(&self.bytes);
        Ok(())
    }
}

impl AppendIo for Disk {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn disk(fail_sync_at: usize) -> Disk {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    Disk {
        bytes: header.encode().to_vec(),
        durable: header.encode().to_vec(),
        syncs: 0,
        fail_sync_at,
    }
}

fn open(disk: &mut Disk) -> WalGroup<'_, Disk> {
    let capacity = NonZeroUsize::new(2).unwrap();
    WalGroup::open(disk, capacity, NonZeroU64::new(10).unwrap()).unwrap()
}

#[test]
fn barrier_without_pending_samples_performs_no_io() {
    let mut disk = disk(0);
    assert_eq!(open(&mut disk).barrier(), Ok(()));
    assert_eq!(disk.syncs, 0);
}

const SERIES: SeriesId = SeriesId(7);

fn sample(t_ns: i64) -> Sample {
    Sample { t_ns, value: 1.5 }
}

fn sync_failure() -> GroupError {
    GroupError::Append(AppendError::Io(io::ErrorKind::Other).into())
}

#[test]
fn acknowledgments_before_the_barrier_survive_a_failed_later_group() {
    let mut disk = disk(2);
    let end;
    {
        let mut group = open(&mut disk);
        let first = group.enqueue(0, SERIES, sample(1)).unwrap();
        assert_eq!(group.barrier(), Ok(()));
        assert_eq!(first.outcome(), Some(&Ok(())));
        end = group.durable_end();
        let second = group.enqueue(1, SERIES, sample(2)).unwrap();
        assert_eq!(group.barrier(), Err(sync_failure()));
        assert_eq!(second.outcome(), Some(&Err(sync_failure())));
        assert_eq!(first.outcome(), Some(&Ok(())));
        assert_eq!(group.durable_end(), end);
    }
    assert_eq!(disk.durable.len(), end);
    disk.bytes.clone_from(&disk.durable);
    let (series, kept, size) = decode_sample(&disk.bytes[WAL_HEADER_LEN..], 16).unwrap();
    assert_eq!((series, kept), (SERIES, sample(1)));
    assert_eq!(WAL_HEADER_LEN + size, end);
    assert_eq!(open(&mut disk).durable_end(), end);
}

#[test]
fn failed_barrier_reaches_the_ticket_and_stays_failed() {
    let mut disk = disk(1);
    {
        let mut group = open(&mut disk);
        let ticket = group.enqueue(0, SERIES, sample(1)).unwrap();
        assert_eq!(group.barrier(), Err(sync_failure()));
        assert_eq!(ticket.outcome(), Some(&Err(sync_failure())));
        assert_eq!(group.durable_end(), WAL_HEADER_LEN);
        assert_eq!(group.barrier(), Err(sync_failure()));
    }
    assert_eq!(disk.syncs, 1);
}

#[test]
fn barrier_reports_a_batch_that_already_failed_in_poll() {
    let mut disk = disk(1);
    let mut group = open(&mut disk);
    let ticket = group.enqueue(0, SERIES, sample(1)).unwrap();
    assert_eq!(group.poll(10), Err(sync_failure()));
    assert_eq!(group.flush(), Ok(false));
    assert_eq!(group.barrier(), Err(sync_failure()));
    assert_eq!(ticket.outcome(), Some(&Err(sync_failure())));
}
