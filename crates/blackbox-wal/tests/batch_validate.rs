use blackbox_wal::{AppendIo, RepairIo, WalAppender};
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

#[test]
fn empty_batch_performs_no_io() {
    let mut backend = empty_wal();
    let mut wal = WalAppender::open(&mut backend).unwrap();
    assert_eq!(wal.append_batch(&[]), Ok(()));
    assert_eq!(wal.confirmed_durable_end(), None);
    drop(wal);
    assert_eq!((backend.bytes.len(), backend.syncs), (16, 0));
}
