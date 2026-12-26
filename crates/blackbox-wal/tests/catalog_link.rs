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

const FIRST: Sample = Sample {
    t_ns: 7,
    value: 1.5,
};

fn key(name: &str) -> ChannelKey {
    ChannelKey::new(name, &[("unit", "bar"), ("axle", "front")]).unwrap()
}

fn wal_disk() -> Disk {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    Disk {
        bytes: header.encode().to_vec(),
        synced: WAL_HEADER_LEN,
    }
}

// Registers channel A, appends its first sample and returns both files.
fn run() -> (Disk, Disk) {
    let mut catalog_io = Disk::default();
    let mut wal_io = wal_disk();
    let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    let id = catalog.register(key("A")).unwrap();
    let mut wal = WalAppender::open(&mut wal_io).unwrap();
    wal.append(id, FIRST).unwrap();
    (catalog_io, wal_io)
}

// Reopens both files, registers channel B and resolves every recovered sample.
fn recover(mut catalog_io: Disk, wal_io: Disk) -> Vec<Sample> {
    let original = (catalog_io.bytes.clone(), wal_io.bytes.clone());
    let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    catalog.register(key("B")).unwrap();
    let mut samples = Vec::new();
    let mut offset = WAL_HEADER_LEN;
    while offset < wal_io.bytes.len() {
        let tail = &wal_io.bytes[offset..];
        let (id, sample, consumed) = decode_sample(tail, offset as u64).unwrap();
        let resolved = catalog.iter().find(|entry| entry.0 == id);
        let resolved = resolved.map(|entry| entry.1);
        assert_eq!(resolved, Some(&key("A")), "files: {original:?}");
        samples.push(sample);
        offset += consumed;
    }
    samples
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

#[test]
fn acknowledged_first_sample_resolves_after_a_crash() {
    let (mut catalog_io, mut wal_io) = run();
    catalog_io.crash();
    wal_io.crash();
    assert_eq!(recover(catalog_io, wal_io), [FIRST]);
}
