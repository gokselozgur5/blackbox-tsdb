use blackbox_bridge::csvin::CsvSchema;
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{AppendIo, RepairIo, SeriesId, WalHeader};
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

fn open() -> (MemoryWal, Engine) {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    (
        MemoryWal(header.encode().to_vec()),
        Engine::new(Head::new(4, 8)),
    )
}

const CHANNEL: &str = "imu,\"ax\"\n\u{03b2}";
const FIXTURE: &str = concat!(
    "channel,t_ns,value\r\n",
    "\"imu,\"\"ax\"\"\n\u{03b2}\",1700000000000000000,1.25\r\n",
    "plain,2,-0.0\r\n",
);

fn expected() -> Vec<(u32, i64, u64)> {
    vec![
        (1, 1_700_000_000_000_000_000, 1.25f64.to_bits()),
        (2, 2, (-0.0f64).to_bits()),
    ]
}

fn schema() -> CsvSchema {
    let mut schema = CsvSchema::new();
    schema.insert(CHANNEL, SeriesId(1));
    schema.insert("plain", SeriesId(2));
    schema
}

#[test]
fn fixture_keeps_quotes_newline_utf8_and_crlf() {
    let _keep = open();
    assert!(FIXTURE.as_bytes().windows(2).any(|pair| pair == b"\r\n"));
    assert!(FIXTURE.contains("\"\""));
    assert!(FIXTURE.contains('\n') && FIXTURE.contains('\u{03b2}'));
    assert_eq!(schema().series(CHANNEL), Some(SeriesId(1)));
    assert_eq!(expected().len(), 2);
}
