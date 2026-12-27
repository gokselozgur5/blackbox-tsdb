use std::io;

use blackbox_wal::{AppendIo, RepairIo, WalAppender, WalHeader};

struct Memory(Vec<u8>);

impl RepairIo for Memory {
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

impl AppendIo for Memory {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn empty_log() -> Memory {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    Memory(header.encode().to_vec())
}

fn reopened_count(log: &mut Memory) -> usize {
    WalAppender::open(log).unwrap().unsealed_records()
}

#[test]
fn an_empty_log_has_no_unsealed_records() {
    assert_eq!(reopened_count(&mut empty_log()), 0);
}
