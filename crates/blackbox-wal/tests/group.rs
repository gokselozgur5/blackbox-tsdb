use blackbox_wal::{AppendIo, RepairIo, WalHeader};
use std::io;

#[derive(Default)]
struct MemoryWal {
    bytes: Vec<u8>,
    durable_len: usize,
    syncs: usize,
}

impl MemoryWal {
    fn new() -> Self {
        let bytes = WalHeader {
            flags: 0,
            created_ns: 0,
        }
        .encode()
        .to_vec();
        Self {
            durable_len: bytes.len(),
            bytes,
            ..Self::default()
        }
    }
}

impl RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.bytes.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        self.syncs += 1;
        self.durable_len = self.bytes.len();
        Ok(())
    }
}

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}
