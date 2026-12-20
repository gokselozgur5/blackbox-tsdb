// Independently archived WAL v1 bytes. Little-endian, not produced by the crate.
const HEADER: [u8; 16] = *b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0";
const FRAME_A: [u8; 26] = [
    0x78, 0x00, 0x67, 0x9b, 8, 0, 7, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
];
const FRAME_B: [u8; 26] = [
    0xad, 0xae, 0xe3, 0x5c, 8, 0, 7, 0, 0, 0, 43, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xf8, 0x3f,
];

struct MemoryWal {
    bytes: Vec<u8>,
    durable: Vec<u8>,
}

impl MemoryWal {
    fn new() -> Self {
        Self {
            bytes: HEADER.to_vec(),
            durable: HEADER.to_vec(),
        }
    }

    fn power_loss(&mut self) {
        self.bytes.clone_from(&self.durable);
    }
}

impl blackbox_wal::RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> std::io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }

    fn truncate(&mut self, len: u64) -> std::io::Result<()> {
        self.bytes.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> std::io::Result<()> {
        self.durable.clone_from(&self.bytes);
        Ok(())
    }
}

impl blackbox_wal::AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}
