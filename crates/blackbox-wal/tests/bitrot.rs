use blackbox_wal::{plan_repair, RepairError, RepairIo, StorageError};
use std::io;

const HEADER: [u8; 16] = *b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0";
const PREFIX_FRAME: [u8; 26] = [
    0x78, 0x00, 0x67, 0x9b, 8, 0, 7, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
];
const TARGET_FRAME: [u8; 26] = [
    0xad, 0xae, 0xe3, 0x5c, 8, 0, 7, 0, 0, 0, 43, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xf8, 0x3f,
];
const TARGET_OFFSET: usize = HEADER.len() + PREFIX_FRAME.len();

struct MemoryWal(Vec<u8>);

impl RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn refuses_every_interior_frame_bit_flip() {
    let mut original = [
        HEADER.as_slice(),
        &PREFIX_FRAME,
        &TARGET_FRAME,
        &PREFIX_FRAME,
    ]
    .concat();
    // Keep the largest single-bit length change (8 XOR 32768) within the file.
    original.extend_from_slice(&PREFIX_FRAME.repeat(1261));
    let mut wal = MemoryWal(original.clone());
    let recovered = plan_repair(&mut wal).unwrap().apply().unwrap();
    assert_eq!(recovered, original, "unmodified fixture: recovered bytes");
    assert_eq!(wal.0, original, "unmodified fixture: stored bytes");

    for (field, bytes) in [
        ("checksum", 0..4),
        ("length", 4..6),
        ("series", 6..10),
        ("timestamp", 10..18),
        ("payload", 18..TARGET_FRAME.len()),
    ] {
        for byte in bytes {
            for bit in 0..8 {
                let mut damaged = original.clone();
                damaged[TARGET_OFFSET + byte] ^= 1 << bit;
                let mut wal = MemoryWal(damaged.clone());
                let result = plan_repair(&mut wal).and_then(|plan| plan.apply());
                let case = format!("{field}, frame byte {byte}, bit {bit}");
                assert_eq!(wal.0, damaged, "{case}: storage changed");
                assert!(
                    matches!(&result, Err(RepairError::InvalidWal(StorageError::CorruptFrame { offset, .. })) if *offset == TARGET_OFFSET as u64),
                    "{case}: expected corruption at offset {TARGET_OFFSET}, got {result:?}"
                );
            }
        }
    }
}

#[test]
fn refuses_interior_length_past_eof_before_valid_record() {
    let mut damaged = [&HEADER[..], &PREFIX_FRAME, &TARGET_FRAME, &PREFIX_FRAME].concat();
    damaged[TARGET_OFFSET + 5] ^= 0x80;
    let mut wal = MemoryWal(damaged.clone());
    let result = plan_repair(&mut wal).and_then(|plan| plan.apply());

    assert_eq!(wal.0, damaged, "storage changed");
    // The frame length is 18 + (8 XOR 32768) = 32794.
    assert!(
        matches!(
            &result,
            Err(RepairError::InvalidWal(StorageError::BoundsViolation {
                offset: 42,
                len: 32_794,
            }))
        ),
        "expected bounds violation at offset 42 with length 32794, got {result:?}"
    );
}

#[test]
fn repairs_terminal_checksum_bit_flips() {
    use blackbox_wal::{RecoveryAction, RecoveryScan};

    let prefix = [HEADER.as_slice(), &PREFIX_FRAME].concat();
    let original = [prefix.as_slice(), &TARGET_FRAME].concat();
    for byte in 0..4 {
        for bit in 0..8 {
            let mut wal = MemoryWal(original.clone());
            wal.0[TARGET_OFFSET + byte] ^= 1 << bit;
            let case = format!("checksum, frame byte {byte}, bit {bit}");
            let plan = plan_repair(&mut wal).unwrap_or_else(|error| panic!("{case}: {error:?}"));
            assert_eq!(
                plan.scan(),
                RecoveryScan {
                    valid_prefix: TARGET_OFFSET as u64,
                    action: RecoveryAction::TruncateChecksumMismatch,
                },
                "{case}"
            );
            let recovered = plan
                .apply()
                .unwrap_or_else(|error| panic!("{case}: {error:?}"));
            assert_eq!(recovered, prefix, "{case}: recovered bytes");
            assert_eq!(wal.0, prefix, "{case}: stored bytes");
        }
    }
}
