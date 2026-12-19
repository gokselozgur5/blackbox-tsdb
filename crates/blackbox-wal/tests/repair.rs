use blackbox_wal::{plan_repair, RepairIo};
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
    truncates: usize,
    syncs: usize,
}

impl RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.truncates += 1;
        self.bytes.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        self.syncs += 1;
        Ok(())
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
