use blackbox_engine::{
    budget::{BudgetError, DEFAULT_BUFFER_BYTES},
    engine::{Engine, EngineError},
    head::{Head, HeadError},
};
use blackbox_wal::{AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader};
use std::{io, mem::size_of};

const SAMPLE: Sample = Sample {
    t_ns: 29,
    value: 1.25,
};

struct MemoryWal(Vec<u8>);

impl Default for MemoryWal {
    fn default() -> Self {
        Self(
            WalHeader {
                flags: 0,
                created_ns: 0,
            }
            .encode()
            .to_vec(),
        )
    }
}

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

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}
