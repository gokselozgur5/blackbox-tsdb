use blackbox_bridge::csv_schema::{import_mapped_csv, ColumnMap, CsvSchemaError};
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

fn open() -> (MemoryWal, MemoryWal, Engine) {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    (
        MemoryWal(Vec::new()),
        MemoryWal(header.encode().to_vec()),
        Engine::new(Head::new(4, 8)),
    )
}

fn mapping() -> ColumnMap {
    let mut mapping = ColumnMap::new("t_ns");
    mapping.map_channel("ax", "imu.ax", "m/s2");
    mapping.map_channel("ay", "imu.ay", "m/s2");
    mapping
}

#[test]
fn remaps_reordered_columns_with_units_and_nanoseconds() {
    let (mut catalog_io, mut wal_io, engine) = open();
    let csv = concat!(
        "ax,t_ns,ay\n",
        "1.25,1700000000000000001,-0.0\n",
        "2.5,1700000000000000002,3.5\n",
    );
    let n = {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mapped_csv(csv.as_bytes(), &mapping(), &mut catalog, &engine, &mut wal).unwrap()
    };
    assert_eq!(n, 2);
    let catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    let ax = ChannelKey::new("imu.ax", &[("unit", "m/s2")]).unwrap();
    let ay = ChannelKey::new("imu.ay", &[("unit", "m/s2")]).unwrap();
    assert_eq!(catalog.get(&ax), Some(SeriesId(0)));
    assert_eq!(catalog.get(&ay), Some(SeriesId(1)));
    let snap = engine.snapshot().unwrap();
    let xs = snap.scan(SeriesId(0), i64::MIN, i64::MAX).unwrap();
    let ys = snap.scan(SeriesId(1), i64::MIN, i64::MAX).unwrap();
    assert_eq!(xs[0].t_ns, 1_700_000_000_000_000_001);
    assert_eq!(xs[0].value.to_bits(), 1.25f64.to_bits());
    assert_eq!(ys[0].t_ns, 1_700_000_000_000_000_001);
    assert_eq!(ys[0].value.to_bits(), (-0.0f64).to_bits());
    assert_eq!(xs[1].t_ns, 1_700_000_000_000_000_002);
}

fn catalog_empty(catalog_io: &mut MemoryWal) -> bool {
    let catalog = SeriesCatalog::open(catalog_io).unwrap();
    catalog
        .get(&ChannelKey::new("imu.ax", &[("unit", "m/s2")]).unwrap())
        .is_none()
        && catalog
            .get(&ChannelKey::new("imu.ay", &[("unit", "m/s2")]).unwrap())
            .is_none()
}

#[test]
fn missing_column_is_rejected_before_registration() {
    let (mut catalog_io, mut wal_io, engine) = open();
    let err = {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mapped_csv(
            "ax,ay\n1.25,-0.0\n".as_bytes(),
            &mapping(),
            &mut catalog,
            &engine,
            &mut wal,
        )
        .unwrap_err()
    };
    assert_eq!(
        err,
        CsvSchemaError::MissingColumn {
            column: "t_ns".into()
        }
    );
    assert!(catalog_empty(&mut catalog_io));
}

#[test]
fn ambiguous_column_is_rejected_before_registration() {
    let (mut catalog_io, mut wal_io, engine) = open();
    let err = {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mapped_csv(
            "t_ns,ax,ax\n1,1.25,-0.0\n".as_bytes(),
            &mapping(),
            &mut catalog,
            &engine,
            &mut wal,
        )
        .unwrap_err()
    };
    assert_eq!(
        err,
        CsvSchemaError::AmbiguousColumn {
            column: "ax".into()
        }
    );
    assert!(catalog_empty(&mut catalog_io));
}
