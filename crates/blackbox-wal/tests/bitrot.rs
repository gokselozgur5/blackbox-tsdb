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
