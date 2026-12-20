use blackbox_bridge::mcapin::import_mcap;
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{AppendIo, RepairIo, SeriesCatalog, WalAppender, WalHeader};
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

fn append(engine: &Engine, wal_io: &mut MemoryWal, series: u32, t_ns: i64, value: f64) {
    let mut wal = WalAppender::open(wal_io).unwrap();
    engine
        .append(
            &mut wal,
            blackbox_wal::SeriesId(series),
            blackbox_wal::Sample { t_ns, value },
        )
        .unwrap();
}

fn import_recording(recording: &[u8]) -> (MemoryWal, Engine) {
    let mut catalog_io = MemoryWal(Vec::new());
    let (mut wal_io, engine) = open();
    {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mcap(recording, &mut catalog, &engine, &mut wal).unwrap();
    }
    (catalog_io, engine)
}
