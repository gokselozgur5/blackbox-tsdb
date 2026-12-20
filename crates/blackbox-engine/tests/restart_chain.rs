use blackbox_wal::{decode_sample, plan_repair, LockedWal, RepairIo, WalHeader, WAL_HEADER_LEN};
use std::fs::{self, OpenOptions};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const HEADER: [u8; 16] = *b"BWAL\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
const CONFIRMED: [u8; 26] = [
    0x78, 0x00, 0x67, 0x9b, 8, 0, 7, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
];
const TORN: [u8; 10] = [0xad, 0xae, 0xe3, 0x5c, 8, 0, 7, 0, 0, 0];
const EXPECTED: [(u32, i64, u64); 1] = [(7, 42, (-0.0f64).to_bits())];

fn original_image() -> Vec<u8> {
    [HEADER.as_slice(), CONFIRMED.as_slice(), TORN.as_slice()].concat()
}

fn confirmed_prefix() -> Vec<u8> {
    [HEADER.as_slice(), CONFIRMED.as_slice()].concat()
}

fn decode_samples(bytes: &[u8]) -> Vec<(u32, i64, u64)> {
    WalHeader::decode(bytes).unwrap();
    let mut offset = WAL_HEADER_LEN;
    let mut samples = Vec::new();
    while offset < bytes.len() {
        let (series, sample, consumed) = decode_sample(&bytes[offset..], offset as u64).unwrap();
        samples.push((series.0, sample.t_ns, sample.value.to_bits()));
        offset += consumed;
    }
    samples
}

fn recover(path: &Path) -> Vec<u8> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let mut wal = LockedWal::lock(file).unwrap();
    plan_repair(&mut wal).unwrap().apply().unwrap()
}

struct InterruptedWal {
    inner: LockedWal,
    fail_truncate: bool,
}

impl RepairIo for InterruptedWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        self.inner.read_snapshot()
    }
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        if self.fail_truncate {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.inner.truncate(len)
    }
    fn sync(&mut self) -> io::Result<()> {
        if self.fail_truncate {
            return self.inner.sync();
        }
        Err(io::ErrorKind::Interrupted.into())
    }
    fn repair_sync_required(&self) -> bool {
        self.inner.repair_sync_required()
    }
}

fn interrupt_sync(path: &Path, original: &[u8], fail_truncate: bool) {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let mut wal = InterruptedWal {
        inner: LockedWal::lock(file).unwrap(),
        fail_truncate,
    };
    assert!(plan_repair(&mut wal).unwrap().apply().is_err());
    drop(wal);
    fs::write(path, original).unwrap();
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "blackbox-restart-chain-{}-{}-{sequence}",
            std::process::id(),
            nonce.as_nanos()
        ));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn disposable_fixture_starts_empty_and_is_removed() {
    let path = {
        let fixture = Fixture::new();
        assert!(fixture.0.is_dir());
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 0);
        fixture.0.clone()
    };
    assert!(!path.exists());
}

#[test]
fn original_image_keeps_one_confirmed_sample() {
    let fixture = Fixture::new();
    let path = fixture.0.join("tail.wal");
    let original = original_image();
    fs::write(&path, &original).unwrap();
    let retained = fs::read(&path).unwrap();
    assert_eq!(retained, original);
    assert_eq!(decode_samples(&confirmed_prefix()), EXPECTED);
    assert_eq!(retained, original_image());
}

#[test]
fn uninterrupted_recovery_keeps_confirmed_samples() {
    let fixture = Fixture::new();
    let path = fixture.0.join("tail.wal");
    let original = original_image();
    fs::write(&path, &original).unwrap();
    let recovered = recover(&path);
    assert_eq!(recovered, confirmed_prefix(), "original {original:?}");
    assert_eq!(decode_samples(&recovered), EXPECTED);
    assert_eq!(fs::read(&path).unwrap(), confirmed_prefix());
}

#[test]
fn first_restart_stops_before_repair_sync_then_reopens() {
    for fail_truncate in [true, false] {
        let fixture = Fixture::new();
        let path = fixture.0.join("tail.wal");
        let original = original_image();
        fs::write(&path, &original).unwrap();
        interrupt_sync(&path, &original, fail_truncate);
        assert_eq!(recover(&path), confirmed_prefix());
    }
}
