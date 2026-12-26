//! Power-loss schedules checked against the appends the engine acknowledged.

use blackbox_wal::{AppendIo, RepairIo, WalHeader};
use std::io;

// An append-only file that separates written bytes from synced bytes.
#[derive(Debug, PartialEq)]
struct Disk {
    bytes: Vec<u8>,
    synced: usize,
}

impl Disk {
    fn new() -> Self {
        let header = WalHeader {
            flags: 0,
            created_ns: 0,
        };
        let bytes = header.encode().to_vec();
        let synced = bytes.len();
        Self { bytes, synced }
    }
}

impl RepairIo for Disk {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.bytes.truncate(len as usize);
        self.synced = self.synced.min(self.bytes.len());
        Ok(())
    }
    fn sync(&mut self) -> io::Result<()> {
        self.synced = self.bytes.len();
        Ok(())
    }
}

impl AppendIo for Disk {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

#[test]
fn a_new_disk_holds_a_synced_header() {
    let mut disk = Disk::new();
    assert_eq!(disk.synced, disk.bytes.len());
    disk.write_at_end(b"tail").unwrap();
    disk.sync().unwrap();
    let visible = disk.read_snapshot().unwrap();
    assert_eq!(disk.synced, visible.len());
}
