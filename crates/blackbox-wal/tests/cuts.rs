use blackbox_wal::RepairIo;
use blackbox_wal::{plan_repair, scan_recovery, LockedWal, RecoveryAction, RecoveryScan};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

const HEADER: &[u8] = b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0";
const A: &[u8] = &[
    0x78, 0x00, 0x67, 0x9b, 8, 0, 7, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
];
const B: &[u8] = &[
    181, 39, 119, 73, 4, 0, 9, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 1, 2, 3, 4,
];
const FRAMES: [&[u8]; 10] = [A, A, A, A, B, A, A, A, A, A];

fn fixture() -> (Vec<u8>, Vec<usize>) {
    let mut bytes = HEADER.to_vec();
    let mut boundaries = vec![bytes.len()];
    for frame in FRAMES {
        bytes.extend_from_slice(frame);
        boundaries.push(bytes.len());
    }
    (bytes, boundaries)
}

#[test]
fn repairs_every_terminal_cut_through_256_bytes() {
    let (bytes, boundaries) = fixture();
    assert_eq!(bytes.len() - HEADER.len(), 256);

    for cut in 0..=256 {
        let retained = bytes.len() - cut;
        let boundary = *boundaries.iter().rfind(|&&end| end <= retained).unwrap();
        let action = if retained == boundary {
            RecoveryAction::Keep
        } else {
            RecoveryAction::TruncateIncompleteFrame
        };
        assert_eq!(
            scan_recovery(&bytes[..retained]),
            Ok(RecoveryScan {
                valid_prefix: boundary as u64,
                action,
            }),
            "cut {cut} bytes, retained {retained}"
        );
        let file = TempWal::create(&bytes[..retained])
            .unwrap_or_else(|err| panic!("cut {cut} bytes: create WAL: {err}"));
        let mut wal = file
            .open()
            .unwrap_or_else(|err| panic!("cut {cut} bytes: open WAL: {err}"));
        let repaired = plan_repair(&mut wal)
            .and_then(|plan| plan.apply())
            .unwrap_or_else(|err| panic!("cut {cut} bytes: repair failed: {err:?}"));
        assert_eq!(repaired, bytes[..boundary], "cut {cut} bytes");
    }
}

struct TempWal(PathBuf);

impl TempWal {
    fn create(bytes: &[u8]) -> io::Result<Self> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "blackbox-wal-cuts-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        let fixture = Self(path);
        file.write_all(bytes)?;
        Ok(fixture)
    }

    fn open(&self) -> io::Result<LockedWal> {
        LockedWal::lock(OpenOptions::new().read(true).write(true).open(&self.0)?)
    }
}

impl Drop for TempWal {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct NoWrites(LockedWal);

impl RepairIo for NoWrites {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        self.0.read_snapshot()
    }

    fn truncate(&mut self, _len: u64) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected truncation",
        ))
    }

    fn sync(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unexpected sync",
        ))
    }

    fn repair_sync_required(&self) -> bool {
        self.0.repair_sync_required()
    }
}

#[test]
fn repaired_multi_record_wal_is_stable_across_two_reopens() {
    let (bytes, boundaries) = fixture();
    let end = boundaries[5];
    let expected = &bytes[..end];
    let file = TempWal::create(&bytes[..end + 19]).unwrap();
    let mut wal = file.open().unwrap();
    assert_eq!(plan_repair(&mut wal).unwrap().apply().unwrap(), expected);
    drop(wal);

    for pass in 1..=2 {
        let mut wal = NoWrites(file.open().unwrap());
        let plan = plan_repair(&mut wal).unwrap();
        assert_eq!(plan.scan().action, RecoveryAction::Keep, "reopen {pass}");
        let reopened = plan
            .apply()
            .unwrap_or_else(|err| panic!("reopen {pass}: {err:?}"));
        assert_eq!(reopened, expected, "reopen {pass}");
        drop(wal);
        assert_eq!(fs::read(&file.0).unwrap(), expected, "reopen {pass}");
    }
}
