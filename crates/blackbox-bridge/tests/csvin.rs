use blackbox_bridge::csvin::{import_csv, CsvInError, CsvSchema};
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{AppendIo, RepairIo, SeriesId, WalAppender, WalHeader};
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

#[test]
fn imports_quoted_channels_epochs_and_exact_values() {
    let (mut backend, engine) = open();
    let mut schema = CsvSchema::new();
    schema.insert("imu,ax", SeriesId(1));
    schema.insert("imu.ay", SeriesId(2));
    let csv = concat!(
        "channel,t_ns,value\n",
        "\"imu,ax\",1700000000000000000,1.25\n",
        "\"imu.ay\",1700000000000000001,-0.0\n",
    );
    let n = {
        let mut wal = WalAppender::open(&mut backend).unwrap();
        import_csv(csv.as_bytes(), &schema, &engine, &mut wal).unwrap()
    };
    assert_eq!(n, 2);
    let snap = engine.snapshot().unwrap();
    let ax = snap.scan(SeriesId(1), i64::MIN, i64::MAX).unwrap();
    let ay = snap.scan(SeriesId(2), i64::MIN, i64::MAX).unwrap();
    assert_eq!(ax[0].t_ns, 1_700_000_000_000_000_000);
    assert_eq!(ax[0].value.to_bits(), 1.25f64.to_bits());
    assert_eq!(ay[0].t_ns, 1_700_000_000_000_000_001);
    assert_eq!(ay[0].value.to_bits(), (-0.0f64).to_bits());
}

#[test]
fn malformed_field_reports_row_and_keeps_prefix() {
    let (mut backend, engine) = open();
    let mut schema = CsvSchema::new();
    schema.insert("imu,ax", SeriesId(1));
    let csv = concat!(
        "channel,t_ns,value\n",
        "\"imu,ax\",100,1.25\n",
        "\"imu,ax\",bad,2.5\n",
        "\"imu,ax\",300,3.0\n",
    );
    let err = {
        let mut wal = WalAppender::open(&mut backend).unwrap();
        import_csv(csv.as_bytes(), &schema, &engine, &mut wal).unwrap_err()
    };
    assert_eq!(err, CsvInError::Malformed { row: 3 });
    let snap = engine.snapshot().unwrap();
    let kept = snap.scan(SeriesId(1), i64::MIN, i64::MAX).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].t_ns, 100);
    assert_eq!(kept[0].value.to_bits(), 1.25f64.to_bits());
}
