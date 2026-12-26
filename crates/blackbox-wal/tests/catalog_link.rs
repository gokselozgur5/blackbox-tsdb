use blackbox_wal::*;
use std::io;

// An append-only file that separates written bytes from synced bytes.
#[derive(Default)]
struct Disk {
    bytes: Vec<u8>,
    synced: usize,
}

impl Disk {
    // A crash loses every byte written after the last sync.
    fn crash(&mut self) {
        self.bytes.truncate(self.synced);
    }
}

impl RepairIo for Disk {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }
    fn truncate(&mut self, _: u64) -> io::Result<()> {
        unreachable!("catalog linking never truncates")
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
fn disk_crash_drops_only_unsynced_bytes() {
    let mut disk = Disk::default();
    disk.write_at_end(b"kept").unwrap();
    disk.sync().unwrap();
    disk.write_at_end(b"lost").unwrap();
    disk.crash();
    assert_eq!(disk.read_snapshot().unwrap(), b"kept");
}
