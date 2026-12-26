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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    CatalogWrite,
    CatalogSync,
    SampleWrite,
    SampleSync,
}

fn inject(io: &mut RecordingIo<Disk>, index: usize) {
    let kind = io::ErrorKind::Other;
    io.inject(index, InjectedFault::Fail { kind });
}

// Registers channel A, then appends its first sample only if registration succeeded.
fn run(fault: Fault) -> (Disk, Disk, bool) {
    let mut catalog_io = RecordingIo::new(Disk::default());
    let mut wal_io = RecordingIo::new(wal_disk());
    // Catalog calls 0..=2 read and initialize the file. WAL call 0 reads it.
    match fault {
        Fault::None => {}
        Fault::CatalogWrite => inject(&mut catalog_io, 3),
        Fault::CatalogSync => inject(&mut catalog_io, 4),
        Fault::SampleWrite => inject(&mut wal_io, 1),
        Fault::SampleSync => inject(&mut wal_io, 2),
    }
    let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    let acknowledged = catalog.register(key("A")).is_ok_and(|id| {
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        wal.append(id, FIRST).is_ok()
    });
    let catalog_disk = std::mem::take(catalog_io.inner_mut());
    let wal_disk = std::mem::take(wal_io.inner_mut());
    (catalog_disk, wal_disk, acknowledged)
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
fn every_recovered_sample_resolves_after_a_crash_at_each_storage_event() {
    use Fault::*;
    for fault in [None, CatalogWrite, CatalogSync, SampleWrite, SampleSync] {
        // Each file may independently keep or lose its unsynced tail.
        for (keep_catalog, keep_wal) in [(false, false), (false, true), (true, false), (true, true)]
        {
            let (mut catalog_io, mut wal_io, acknowledged) = run(fault);
            if !keep_catalog {
                catalog_io.crash();
            }
            if !keep_wal {
                wal_io.crash();
            }
            assert_eq!(acknowledged, fault == None, "{fault:?}");
            let survives = fault == None || (fault == SampleSync && keep_wal);
            let expected: &[Sample] = if survives { &[FIRST] } else { &[] };
            let recovered = recover(catalog_io, wal_io);
            assert_eq!(recovered, expected, "{fault:?} {keep_catalog} {keep_wal}");
        }
    }
}

#[test]
fn failed_catalog_sync_exposes_no_id_for_the_rest_of_the_session() {
    let mut catalog_io = RecordingIo::new(Disk::default());
    inject(&mut catalog_io, 4);
    let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();

    let failed = Err(CatalogError::Io(io::ErrorKind::Other));
    assert_eq!(catalog.register(key("A")), failed);
    assert_eq!(catalog.get(&key("A")), None);
    assert_eq!(catalog.register(key("A")), Err(CatalogError::Poisoned));
    assert_eq!(catalog.register(key("B")), Err(CatalogError::Poisoned));
    assert_eq!(catalog.iter().count(), 0);
}
