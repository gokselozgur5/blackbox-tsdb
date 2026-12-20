use blackbox_wal::{AppendIo, RepairIo};
use std::io;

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

impl AppendIo for MemoryWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn put_str(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

fn record(opcode: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![opcode];
    out.extend_from_slice(&(body.len() as u64).to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn finish(data: Vec<u8>) -> Vec<u8> {
    let mut header = Vec::new();
    put_str(&mut header, "");
    put_str(&mut header, "mcap-time-test");
    let mut out = b"\x89MCAP0\r\n".to_vec();
    out.extend(record(0x01, &header));
    out.extend(data);
    out.extend(record(0x0f, &0u32.to_le_bytes()));
    out.extend(record(0x02, &[0u8; 20]));
    out.extend_from_slice(b"\x89MCAP0\r\n");
    out
}

fn schema() -> Vec<u8> {
    let mut body = 1u16.to_le_bytes().to_vec();
    put_str(&mut body, "f64");
    put_str(&mut body, "");
    body.extend_from_slice(&0u32.to_le_bytes());
    record(0x03, &body)
}

fn channel() -> Vec<u8> {
    let mut body = 1u16.to_le_bytes().to_vec();
    body.extend_from_slice(&1u16.to_le_bytes());
    put_str(&mut body, "/imu");
    put_str(&mut body, "raw");
    let mut meta = Vec::new();
    put_str(&mut meta, "axis");
    put_str(&mut meta, "x");
    body.extend_from_slice(&(meta.len() as u32).to_le_bytes());
    body.extend(meta);
    record(0x04, &body)
}

fn message(log_time: u64, publish_time: u64, value: f64) -> Vec<u8> {
    let mut body = 1u16.to_le_bytes().to_vec();
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&log_time.to_le_bytes());
    body.extend_from_slice(&publish_time.to_le_bytes());
    body.extend_from_slice(&value.to_le_bytes());
    record(0x05, &body)
}
