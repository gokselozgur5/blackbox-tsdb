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

    // Synced bytes survive, plus at most `keep` bytes of the unsynced tail.
    fn power_loss(&mut self, keep: usize) {
        self.synced += keep.min(self.bytes.len() - self.synced);
        self.bytes.truncate(self.synced);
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
fn power_loss_keeps_synced_bytes_and_a_bounded_tail() {
    let mut disk = Disk::new();
    let synced = disk.bytes.clone();
    disk.write_at_end(b"tail").unwrap();
    disk.power_loss(2);
    assert_eq!(disk.bytes, [synced.as_slice(), b"ta"].concat());
}
