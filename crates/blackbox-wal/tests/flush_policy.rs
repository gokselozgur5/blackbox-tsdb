use blackbox_wal::{
    encode_sample, AppendError, AppendIo, GroupError, RepairIo, Sample, SeriesId, WalGroup,
    WalHeader, WAL_HEADER_LEN,
};
use std::{io, num::NonZeroU64, num::NonZeroUsize};

struct Disk {
    bytes: Vec<u8>,
    syncs: usize,
    fail_sync: bool,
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
        if self.fail_sync {
            return Err(io::ErrorKind::Other.into());
        }
        Ok(())
    }
}

impl AppendIo for Disk {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

const SERIES: SeriesId = SeriesId(7);
const SAMPLE: Sample = Sample {
    t_ns: 42,
    value: 1.5,
};

fn disk() -> Disk {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    Disk {
        bytes: header.encode().to_vec(),
        syncs: 0,
        fail_sync: false,
    }
}

fn frame_len() -> usize {
    let offset = WAL_HEADER_LEN as u64;
    encode_sample(SERIES, SAMPLE, offset).unwrap().len()
}

fn open(disk: &mut Disk, threshold: usize) -> WalGroup<'_, Disk> {
    let capacity = NonZeroUsize::new(8).unwrap();
    WalGroup::open(disk, capacity, NonZeroU64::new(1_000_000).unwrap())
        .unwrap()
        .with_byte_threshold(NonZeroUsize::new(threshold).unwrap())
}

#[test]
fn second_frame_reaching_the_threshold_flushes_both_with_one_sync() {
    let mut disk = disk();
    let end = WAL_HEADER_LEN + 2 * frame_len();
    {
        let mut group = open(&mut disk, 2 * frame_len());
        let first = group.enqueue(0, SERIES, SAMPLE).unwrap();
        assert_eq!(first.outcome(), None);
        let second = group.enqueue(0, SERIES, SAMPLE).unwrap();
        assert_eq!(first.outcome(), Some(&Ok(())));
        assert_eq!(second.outcome(), Some(&Ok(())));
        assert_eq!((group.durable_end(), group.deadline()), (end, None));
    }
    assert_eq!(disk.syncs, 1);
}

#[test]
fn small_tail_stays_pending_until_the_deadline() {
    let mut disk = disk();
    {
        let mut group = open(&mut disk, 2 * frame_len());
        let ticket = group.enqueue(0, SERIES, SAMPLE).unwrap();
        assert!(!group.poll(999_999).unwrap());
        assert_eq!(ticket.outcome(), None);
        assert!(group.poll(1_000_000).unwrap());
        assert_eq!(ticket.outcome(), Some(&Ok(())));
    }
    assert_eq!(disk.syncs, 1);
}

#[test]
fn frame_larger_than_the_threshold_is_durable_when_enqueue_returns() {
    let mut disk = disk();
    {
        let mut group = open(&mut disk, 1);
        let ticket = group.enqueue(0, SERIES, SAMPLE).unwrap();
        assert_eq!(ticket.outcome(), Some(&Ok(())));
        assert_eq!(group.durable_end(), WAL_HEADER_LEN + frame_len());
    }
    assert_eq!(disk.syncs, 1);
}

#[test]
fn failed_threshold_flush_reports_on_the_ticket_and_poisons_the_session() {
    let mut disk = disk();
    disk.fail_sync = true;
    {
        let mut group = open(&mut disk, 1);
        let ticket = group.enqueue(0, SERIES, SAMPLE).unwrap();
        let failure = GroupError::Append(AppendError::Io(io::ErrorKind::Other).into());
        assert_eq!(ticket.outcome(), Some(&Err(failure.clone())));
        assert_eq!(group.durable_end(), WAL_HEADER_LEN);
        assert_eq!(group.barrier(), Err(failure));
        assert_eq!(
            group.enqueue(1, SERIES, SAMPLE).unwrap_err(),
            GroupError::Append(AppendError::Poisoned.into())
        );
    }
    assert_eq!(disk.syncs, 1);
}
