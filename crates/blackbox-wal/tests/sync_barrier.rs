use blackbox_wal::{AppendIo, RepairIo, WalGroup, WalHeader};
use std::{io, num::NonZeroU64, num::NonZeroUsize};

struct Disk {
    bytes: Vec<u8>,
    syncs: usize,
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
        Ok(())
    }
}

impl AppendIo for Disk {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn disk() -> Disk {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    Disk {
        bytes: header.encode().to_vec(),
        syncs: 0,
    }
}

fn open(disk: &mut Disk) -> WalGroup<'_, Disk> {
    let capacity = NonZeroUsize::new(2).unwrap();
    WalGroup::open(disk, capacity, NonZeroU64::new(10).unwrap()).unwrap()
}

#[test]
fn barrier_without_pending_samples_performs_no_io() {
    let mut disk = disk();
    assert_eq!(open(&mut disk).barrier(), Ok(()));
    assert_eq!(disk.syncs, 0);
}
