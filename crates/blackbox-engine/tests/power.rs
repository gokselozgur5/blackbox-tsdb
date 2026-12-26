//! Power-loss schedules checked against the appends the engine acknowledged.

use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{
    decode_sample, plan_repair, AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader,
    WAL_HEADER_LEN,
};
use std::io;

// Series, timestamp and value bits.
type Entry = (u32, i64, u64);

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

fn append<B: AppendIo>(engine: &Engine, wal: &mut WalAppender<'_, B>, entry: Entry) -> bool {
    let (series, t_ns, bits) = entry;
    let value = f64::from_bits(bits);
    let sample = Sample { t_ns, value };
    engine.append(wal, SeriesId(series), sample).is_ok()
}

// Repairs the WAL and decodes every record left in it.
fn recover(disk: &mut Disk) -> Option<Vec<Entry>> {
    let bytes = plan_repair(disk).ok()?.apply().ok()?;
    let mut entries = Vec::new();
    let mut offset = WAL_HEADER_LEN;
    while offset < bytes.len() {
        let (series, sample, consumed) = decode_sample(&bytes[offset..], offset as u64).ok()?;
        entries.push((series.0, sample.t_ns, sample.value.to_bits()));
        offset += consumed;
    }
    Some(entries)
}

// A live snapshot must show exactly the acknowledged samples.
fn visible(engine: &Engine, oracle: &[Entry]) -> bool {
    let snapshot = engine.snapshot().expect("engine lock");
    (1..=3).all(|series| {
        let scanned = snapshot.scan(SeriesId(series), i64::MIN, i64::MAX);
        let scanned = scanned.expect("scan the head").into_iter();
        let expected = oracle.iter().filter(|entry| entry.0 == series);
        scanned
            .map(|sample| (series, sample.t_ns, sample.value.to_bits()))
            .eq(expected.copied())
    })
}

#[test]
fn an_acknowledged_sample_is_visible_and_recovered() {
    let a = (1, 10, 1.0f64.to_bits());
    let engine = Engine::new(Head::default());
    let mut disk = Disk::new();
    let mut wal = WalAppender::open(&mut disk).unwrap();
    assert!(append(&engine, &mut wal, a));
    assert!(visible(&engine, &[a]));
    disk.power_loss(0);
    assert_eq!(recover(&mut disk), Some(vec![a]));
}

#[test]
fn recovery_drops_a_torn_tail() {
    let mut disk = Disk::new();
    disk.write_at_end(b"torn").unwrap();
    disk.power_loss(2);
    assert_eq!(recover(&mut disk), Some(Vec::new()));
}

#[test]
fn power_loss_keeps_synced_bytes_and_a_bounded_tail() {
    let mut disk = Disk::new();
    let synced = disk.bytes.clone();
    disk.write_at_end(b"tail").unwrap();
    disk.power_loss(2);
    assert_eq!(disk.bytes, [synced.as_slice(), b"ta"].concat());
}
