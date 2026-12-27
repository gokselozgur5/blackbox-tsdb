use blackbox_bridge::import_plan::{plan_mcap, ImportPlanError};
use blackbox_bridge::mcapin::McapInError;
use blackbox_wal::{AppendIo, ChannelKey, RepairIo, SeriesCatalog, SeriesId, WalHeader};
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
    put_str(&mut header, "import-plan-test");
    let footer = vec![0u8; 20];
    let mut out = b"\x89MCAP0\r\n".to_vec();
    out.extend(record(0x01, &header));
    out.extend(data);
    out.extend(record(0x0f, &0u32.to_le_bytes()));
    out.extend(record(0x02, &footer));
    out.extend_from_slice(b"\x89MCAP0\r\n");
    out
}

fn schema(id: u16, name: &str) -> Vec<u8> {
    let mut body = id.to_le_bytes().to_vec();
    put_str(&mut body, name);
    put_str(&mut body, "");
    body.extend_from_slice(&0u32.to_le_bytes());
    record(0x03, &body)
}

fn channel(id: u16, schema_id: u16, topic: &str, key: &str, value: &str) -> Vec<u8> {
    let mut body = id.to_le_bytes().to_vec();
    body.extend_from_slice(&schema_id.to_le_bytes());
    put_str(&mut body, topic);
    put_str(&mut body, "raw");
    let mut meta = Vec::new();
    put_str(&mut meta, key);
    put_str(&mut meta, value);
    body.extend_from_slice(&(meta.len() as u32).to_le_bytes());
    body.extend(meta);
    record(0x04, &body)
}

fn message(channel_id: u16, log_time: u64, value: f64) -> Vec<u8> {
    let mut body = channel_id.to_le_bytes().to_vec();
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&log_time.to_le_bytes());
    body.extend_from_slice(&log_time.to_le_bytes());
    body.extend_from_slice(&value.to_le_bytes());
    record(0x05, &body)
}

fn mixed_recording() -> Vec<u8> {
    let mut data = schema(1, "f64");
    data.extend(channel(1, 1, "/imu", "axis", "x"));
    data.extend(channel(2, 1, "/imu", "axis", "y"));
    data.extend(message(1, 100, 1.25));
    data.extend(message(1, 150, 2.5));
    data.extend(message(2, 101, -0.0));
    finish(data)
}

fn open() -> (MemoryWal, MemoryWal) {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    (MemoryWal(Vec::new()), MemoryWal(header.encode().to_vec()))
}

#[test]
fn lists_new_and_existing_identities_with_sample_bounds() {
    let (mut catalog_io, wal_io) = open();
    let axis_x = ChannelKey::new("/imu", &[("axis", "x")]).unwrap();
    let axis_y = ChannelKey::new("/imu", &[("axis", "y")]).unwrap();
    {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        catalog.register(axis_x.clone()).unwrap();
    }
    let catalog_before = catalog_io.0.clone();
    let wal_before = wal_io.0.clone();
    let plan = {
        let catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        plan_mcap(mixed_recording().as_slice(), &catalog).unwrap()
    };
    assert_eq!(plan.channels.len(), 2);
    assert_eq!(plan.channels[0].key, axis_x);
    assert_eq!(plan.channels[0].series, Some(SeriesId(0)));
    assert_eq!(plan.channels[0].min_t_ns, Some(100));
    assert_eq!(plan.channels[0].max_t_ns, Some(150));
    assert_eq!(plan.channels[0].samples, 2);
    assert_eq!(plan.channels[1].key, axis_y);
    assert_eq!(plan.channels[1].series, None);
    assert_eq!(plan.channels[1].min_t_ns, Some(101));
    assert_eq!(plan.channels[1].max_t_ns, Some(101));
    assert_eq!(plan.channels[1].samples, 1);
    assert_eq!(catalog_io.0, catalog_before);
    assert_eq!(wal_io.0, wal_before);
}

#[test]
fn conflicting_schema_mappings_leave_catalog_and_wal_unchanged() {
    let (mut catalog_io, wal_io) = open();
    let axis_x = ChannelKey::new("/imu", &[("axis", "x")]).unwrap();
    {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        catalog.register(axis_x.clone()).unwrap();
    }
    let mut data = schema(1, "f64");
    data.extend(schema(2, "vec3"));
    data.extend(channel(1, 1, "/imu", "axis", "x"));
    data.extend(channel(2, 2, "/imu", "axis", "x"));
    data.extend(message(1, 100, 1.25));
    data.extend(message(2, 101, 2.5));
    let recording = finish(data);
    let catalog_before = catalog_io.0.clone();
    let wal_before = wal_io.0.clone();
    let err = {
        let catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        plan_mcap(recording.as_slice(), &catalog).unwrap_err()
    };
    assert_eq!(err, ImportPlanError::SchemaConflict { key: axis_x });
    assert_eq!(catalog_io.0, catalog_before);
    assert_eq!(wal_io.0, wal_before);
}

#[test]
fn a_recording_that_goes_back_in_time_is_refused_by_the_preview() {
    let (mut catalog_io, _) = open();
    let catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    let plan = |channels: &[(u16, &str)], second: u16, late: u64| {
        let mut data = schema(1, "f64");
        for &(id, topic) in channels {
            data.extend(channel(id, 1, topic, "axis", "x"));
        }
        data.extend(message(1, 200, 1.0));
        data.extend(message(second, late, 2.0));
        plan_mcap(finish(data).as_slice(), &catalog)
    };
    let refused = |channel_id| {
        Err(ImportPlanError::Recording(McapInError::OutOfOrder {
            channel_id,
            log_time: 100,
        }))
    };
    assert_eq!(plan(&[(1, "/imu")], 1, 100), refused(1));
    assert_eq!(plan(&[(1, "/imu"), (2, "/imu")], 2, 100), refused(2));
    let apart = plan(&[(1, "/gps"), (2, "/imu")], 2, 150).unwrap();
    assert_eq!(apart.channels.len(), 2);
}
