use blackbox_bridge::mcapin::import_mcap;
use blackbox_bridge::mcapout::{export_mcap, McapChannel};
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{
    AppendIo, ChannelKey, RepairIo, SeriesCatalog, SeriesId, WalAppender, WalHeader,
};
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

#[test]
fn preserves_channel_associations_ordering_payloads_and_timestamps() {
    let (mut wal_io, engine) = open();
    append(&engine, &mut wal_io, 0, 20, 1.25);
    append(&engine, &mut wal_io, 1, 10, -0.0);
    append(
        &engine,
        &mut wal_io,
        0,
        30,
        f64::from_bits(0x7ff8_0000_0000_0001),
    );
    let ax = ChannelKey::new("/imu", &[("axis", "x")]).unwrap();
    let ay = ChannelKey::new("/imu", &[("axis", "y")]).unwrap();
    let channels = [
        McapChannel {
            key: ax.clone(),
            series: SeriesId(0),
        },
        McapChannel {
            key: ay.clone(),
            series: SeriesId(1),
        },
    ];
    let mut recording = Vec::new();
    let n = export_mcap(&mut recording, &engine.snapshot().unwrap(), &channels).unwrap();
    assert_eq!(n, 3);
    let (mut catalog_io, imported) = import_recording(&recording);
    let catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    assert_eq!(catalog.get(&ax), Some(SeriesId(0)));
    assert_eq!(catalog.get(&ay), Some(SeriesId(1)));
    let snap = imported.snapshot().unwrap();
    let xs = snap.scan(SeriesId(0), i64::MIN, i64::MAX).unwrap();
    let ys = snap.scan(SeriesId(1), i64::MIN, i64::MAX).unwrap();
    assert_eq!(xs.iter().map(|s| s.t_ns).collect::<Vec<_>>(), vec![20, 30]);
    assert_eq!(ys[0].t_ns, 10);
    assert_eq!(xs[0].value.to_bits(), 1.25f64.to_bits());
    assert_eq!(ys[0].value.to_bits(), (-0.0f64).to_bits());
    assert_eq!(xs[1].value.to_bits(), 0x7ff8_0000_0000_0001);
}
