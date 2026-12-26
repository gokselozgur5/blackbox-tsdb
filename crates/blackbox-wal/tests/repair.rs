use blackbox_wal::{plan_repair, RepairError, RepairIo};
use std::io;

const HEADER: [u8; 16] = [0x42, 0x57, 0x41, 0x4c, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const A: [u8; 26] = [
    0x78, 0x00, 0x67, 0x9b, 8, 0, 7, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
];
const B: [u8; 26] = [
    0xad, 0xae, 0xe3, 0x5c, 8, 0, 7, 0, 0, 0, 43, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xf8, 0x3f,
];

#[derive(Default)]
struct MemoryWal {
    bytes: Vec<u8>,
    durable: Vec<u8>,
    pending_truncation: bool,
    truncates: usize,
    syncs: usize,
    fail_sync: bool,
    fail_truncate: bool,
    reads: usize,
    fail_read_at: Option<usize>,
    replacement_at_revalidation: Option<Vec<u8>>,
}

impl RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        self.reads += 1;
        if self.fail_read_at == Some(self.reads) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if self.reads == 2 {
            if let Some(replacement) = self.replacement_at_revalidation.take() {
                self.bytes = replacement;
            }
        }
        Ok(self.bytes.clone())
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.truncates += 1;
        if self.fail_truncate {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.bytes.truncate(len as usize);
        self.pending_truncation = true;
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        self.syncs += 1;
        if self.fail_sync {
            return Err(io::ErrorKind::WriteZero.into());
        }
        self.durable.clone_from(&self.bytes);
        self.pending_truncation = false;
        Ok(())
    }

    fn repair_sync_required(&self) -> bool {
        self.pending_truncation
    }
}

#[test]
fn repairs_each_small_tail_cut_without_writing_on_the_second_pass() {
    let prefix = [HEADER.as_slice(), &A].concat();
    for retained in 0..B.len() {
        let mut wal = MemoryWal {
            bytes: [prefix.as_slice(), &B[..retained]].concat(),
            ..MemoryWal::default()
        };
        for _ in 0..2 {
            assert_eq!(plan_repair(&mut wal).unwrap().apply().unwrap(), prefix);
            let writes = usize::from(retained != 0);
            assert_eq!((wal.truncates, wal.syncs), (writes, writes));
        }
    }
}

#[test]
fn stale_plan_with_same_length_makes_no_writes() {
    let mut wal = MemoryWal {
        bytes: [HEADER.as_slice(), &A, &B[..10]].concat(),
        replacement_at_revalidation: Some([HEADER.as_slice(), &A, &A[..10]].concat()),
        ..MemoryWal::default()
    };
    assert_eq!(
        plan_repair(&mut wal).unwrap().apply(),
        Err(RepairError::StalePlan)
    );
    assert_eq!((wal.truncates, wal.syncs), (0, 0));
}

#[test]
fn read_failures_before_mutation_make_no_writes() {
    for read in 1..=2 {
        let mut wal = MemoryWal {
            bytes: [HEADER.as_slice(), &A, &B[..10]].concat(),
            fail_read_at: Some(read),
            ..MemoryWal::default()
        };
        assert_eq!(
            plan_repair(&mut wal).and_then(|plan| plan.apply()),
            Err(RepairError::Io(io::ErrorKind::Interrupted))
        );
        assert_eq!((wal.truncates, wal.syncs), (0, 0));
    }
}

#[test]
fn invalid_header_and_interior_corruption_make_no_writes() {
    let mut wal = MemoryWal {
        bytes: [HEADER.as_slice(), &A, &B].concat(),
        ..MemoryWal::default()
    };
    wal.bytes[0] ^= 1;
    assert!(matches!(
        plan_repair(&mut wal),
        Err(RepairError::InvalidWal(
            blackbox_wal::StorageError::InvalidMagic
        ))
    ));
    wal.bytes[0] ^= 1;
    wal.bytes[41] ^= 1;
    assert!(matches!(
        plan_repair(&mut wal),
        Err(RepairError::InvalidWal(
            blackbox_wal::StorageError::CorruptFrame { offset: 16, .. }
        ))
    ));
    assert_eq!((wal.truncates, wal.syncs), (0, 0));
}

#[test]
fn repairs_terminal_checksum_damage() {
    let prefix = [HEADER.as_slice(), &A].concat();
    let mut wal = MemoryWal {
        bytes: [prefix.as_slice(), &B].concat(),
        ..MemoryWal::default()
    };
    *wal.bytes.last_mut().unwrap() ^= 1;
    let plan = plan_repair(&mut wal).unwrap();
    assert_eq!(
        plan.scan().action,
        blackbox_wal::RecoveryAction::TruncateChecksumMismatch
    );
    assert_eq!(plan.apply().unwrap(), prefix);
    assert_eq!((wal.truncates, wal.syncs), (1, 1));
}

#[test]
fn propagates_truncate_sync_and_readback_failures() {
    let prefix = [HEADER.as_slice(), &A].concat();
    let original = [prefix.as_slice(), &B[..10]].concat();
    for (expected, syncs) in [
        (io::ErrorKind::PermissionDenied, 0),
        (io::ErrorKind::WriteZero, 1),
        (io::ErrorKind::Interrupted, 1),
    ] {
        let mut wal = MemoryWal {
            bytes: original.clone(),
            fail_truncate: expected == io::ErrorKind::PermissionDenied,
            fail_sync: expected == io::ErrorKind::WriteZero,
            fail_read_at: (expected == io::ErrorKind::Interrupted).then_some(3),
            ..MemoryWal::default()
        };
        assert_eq!(
            plan_repair(&mut wal).unwrap().apply(),
            Err(RepairError::Io(expected))
        );
        assert_eq!((wal.truncates, wal.syncs), (1, syncs));
        assert_eq!(
            wal.reads,
            if expected == io::ErrorKind::Interrupted {
                3
            } else {
                2
            }
        );
        assert_eq!(
            wal.bytes,
            if syncs == 0 {
                &original[..]
            } else {
                &prefix[..]
            }
        );
    }
}

#[test]
fn retries_pending_sync_without_truncating_again() {
    let prefix = [HEADER.as_slice(), &A].concat();
    let original = [prefix.as_slice(), &B[..10]].concat();
    let mut wal = MemoryWal {
        bytes: original.clone(),
        durable: original.clone(),
        fail_sync: true,
        ..MemoryWal::default()
    };

    for attempt in 1..=2 {
        assert_eq!(
            plan_repair(&mut wal).unwrap().apply(),
            Err(RepairError::Io(io::ErrorKind::WriteZero))
        );
        assert_eq!((wal.truncates, wal.syncs), (1, attempt));
        assert_eq!(wal.bytes, prefix);
        assert_eq!(wal.durable, original);
    }

    wal.fail_sync = false;
    let reads_before_retry = wal.reads;
    assert_eq!(plan_repair(&mut wal).unwrap().apply().unwrap(), prefix);
    assert_eq!(wal.reads, reads_before_retry + 3);
    assert_eq!(wal.durable, prefix);
    assert_eq!((wal.truncates, wal.syncs), (1, 3));

    assert_eq!(plan_repair(&mut wal).unwrap().apply().unwrap(), prefix);
    assert_eq!((wal.truncates, wal.syncs), (1, 3));
}

#[test]
fn repairs_every_retained_length_through_256_bytes() {
    let prefix = [HEADER.as_slice(), &A].concat();
    let frame = blackbox_wal::WalFrame {
        series: blackbox_wal::SeriesId(7),
        t_ns: 43,
        payload: &[0xff; 256],
    }
    .encode(prefix.len() as u64)
    .unwrap();
    for retained in 0..=256 {
        let mut wal = MemoryWal {
            bytes: [prefix.as_slice(), &frame[..retained]].concat(),
            ..MemoryWal::default()
        };
        assert_eq!(
            plan_repair(&mut wal).unwrap().apply().unwrap(),
            prefix,
            "retained {retained}"
        );
        let writes = usize::from(retained != 0);
        assert_eq!((wal.truncates, wal.syncs), (writes, writes));
    }
}

#[test]
fn reopens_an_isolated_repaired_file_twice() -> io::Result<()> {
    use blackbox_wal::{decode_sample, LockedWal, RecoveryAction, SeriesId, WAL_HEADER_LEN};
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "blackbox-wal-repair-{}-{}",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    let fixture = Fixture(path);
    let prefix = [HEADER.as_slice(), &A].concat();
    file.write_all(&prefix)?;
    file.write_all(&B[..13])?;
    {
        let mut wal = LockedWal::lock(file)?;
        assert_eq!(plan_repair(&mut wal).unwrap().apply().unwrap(), prefix);
    }

    for _ in 0..2 {
        let file = OpenOptions::new().read(true).write(true).open(&fixture.0)?;
        let mut wal = LockedWal::lock(file)?;
        let plan = plan_repair(&mut wal).unwrap();
        assert_eq!(plan.scan().action, RecoveryAction::Keep);
        let bytes = plan.apply().unwrap();
        let records = &bytes[WAL_HEADER_LEN..];
        let (series, sample, consumed) = decode_sample(records, WAL_HEADER_LEN as u64).unwrap();
        assert_eq!(series, SeriesId(7));
        assert_eq!(sample.t_ns, 42);
        assert_eq!(sample.value.to_bits(), (-0.0f64).to_bits());
        assert_eq!(consumed, records.len());
    }
    Ok(())
}

#[test]
fn verified_prefix_excludes_the_torn_tail() {
    let prefix = [HEADER.as_slice(), &A].concat();
    let mut wal = MemoryWal {
        bytes: [prefix.as_slice(), &[1, 2, 3]].concat(),
        ..MemoryWal::default()
    };
    let plan = plan_repair(&mut wal).unwrap();
    assert_eq!(plan.verified_prefix(), prefix);
    assert_eq!((wal.truncates, wal.syncs), (0, 0));
}
