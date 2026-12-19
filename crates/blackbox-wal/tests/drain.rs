use blackbox_wal::{AppendIo, RepairIo, WalGroup, WalHeader};
use std::io;

struct MemoryWal {
    bytes: Vec<u8>,
    syncs: usize,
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
        Ok(())
    }
}

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

#[test]
fn empty_close_is_idempotent_and_does_not_sync() {
    let bytes = WalHeader {
        flags: 0,
        created_ns: 0,
    }
    .encode()
    .to_vec();
    let mut wal = MemoryWal { bytes, syncs: 0 };
    let mut group = WalGroup::open(
        &mut wal,
        2_usize.try_into().unwrap(),
        10_u64.try_into().unwrap(),
    )
    .unwrap();
    assert_eq!(group.close(), Ok(()));
    drop(group);
    assert_eq!(wal.syncs, 0);
}
