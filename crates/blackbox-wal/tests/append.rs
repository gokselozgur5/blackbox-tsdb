use blackbox_wal::{AppendIo, RepairIo};
use std::{collections::VecDeque, io};

#[derive(Default)]
struct MemoryWal {
    bytes: Vec<u8>,
    durable_len: usize,
    events: Vec<&'static str>,
    writes: VecDeque<io::Result<usize>>,
    fail_sync: bool,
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
        self.events.push("sync");
        if self.fail_sync {
            return Err(io::ErrorKind::Other.into());
        }
        self.durable_len = self.bytes.len();
        Ok(())
    }
}

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.events.push("write");
        let len = self.writes.pop_front().unwrap_or(Ok(bytes.len()))?;
        self.bytes.extend_from_slice(&bytes[..len]);
        Ok(len)
    }
}
