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
    put_str(&mut header, "mcap-multi-test");
    let mut out = b"\x89MCAP0\r\n".to_vec();
    out.extend(record(0x01, &header));
    out.extend(data);
    out.extend(record(0x0f, &0u32.to_le_bytes()));
    out.extend(record(0x02, &[0u8; 20]));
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

fn imu_recording() -> Vec<u8> {
    let mut data = schema(1, "imu");
    data.extend(channel(1, 1, "/imu", "axis", "x"));
    data.extend(message(1, 100, 1.25));
    finish(data)
}

fn gps_recording() -> Vec<u8> {
    let mut data = schema(1, "gps");
    data.extend(channel(1, 1, "/gps", "fix", "3d"));
    data.extend(channel(2, 1, "/imu", "axis", "x"));
    data.extend(message(1, 200, 9.5));
    data.extend(message(2, 150, -0.0));
    finish(data)
}

fn expected_imu() -> Vec<(i64, u64)> {
    vec![(100, 1.25f64.to_bits()), (150, (-0.0f64).to_bits())]
}

fn expected_gps() -> Vec<(i64, u64)> {
    vec![(200, 9.5f64.to_bits())]
}

fn import_one(
    recording: &[u8],
    catalog_io: &mut MemoryWal,
    wal_io: &mut MemoryWal,
    engine: &Engine,
) -> usize {
    let mut catalog = SeriesCatalog::open(catalog_io).unwrap();
    let mut wal = WalAppender::open(wal_io).unwrap();
    import_mcap(recording, &mut catalog, engine, &mut wal).unwrap()
}

fn scan_bits(engine: &Engine, series: SeriesId) -> Vec<(i64, u64)> {
    engine
        .snapshot()
        .unwrap()
        .scan(series, i64::MIN, i64::MAX)
        .unwrap()
        .into_iter()
        .map(|sample| (sample.t_ns, sample.value.to_bits()))
        .collect()
}

#[test]
fn reused_channel_ids_keep_distinct_topics_after_sequential_import() {
    let (mut catalog_io, mut wal_io, engine) = open();
    assert_eq!(
        import_one(&imu_recording(), &mut catalog_io, &mut wal_io, &engine),
        1
    );
    assert_eq!(
        import_one(&gps_recording(), &mut catalog_io, &mut wal_io, &engine),
        2
    );
    let catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    let imu = ChannelKey::new("/imu", &[("axis", "x")]).unwrap();
    let gps = ChannelKey::new("/gps", &[("fix", "3d")]).unwrap();
    assert_eq!(catalog.get(&imu), Some(SeriesId(0)));
    assert_eq!(catalog.get(&gps), Some(SeriesId(1)));
    assert_ne!(catalog.get(&imu), catalog.get(&gps));
    assert_eq!(scan_bits(&engine, SeriesId(1)), expected_gps());
    assert_eq!(scan_bits(&engine, SeriesId(0))[0], (100, 1.25f64.to_bits()));
}

#[test]
fn identical_named_channels_resolve_to_the_same_series() {
    let (mut catalog_io, mut wal_io, engine) = open();
    import_one(&imu_recording(), &mut catalog_io, &mut wal_io, &engine);
    let imu = ChannelKey::new("/imu", &[("axis", "x")]).unwrap();
    let first = SeriesCatalog::open(&mut catalog_io).unwrap().get(&imu);
    import_one(&gps_recording(), &mut catalog_io, &mut wal_io, &engine);
    let catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    assert_eq!(first, Some(SeriesId(0)));
    assert_eq!(catalog.get(&imu), first);
    assert_eq!(scan_bits(&engine, SeriesId(0)), expected_imu());
}

fn walk_records(bytes: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut pos = 8usize;
    let mut out = Vec::new();
    while pos + 9 <= bytes.len() {
        let opcode = bytes[pos];
        let len = u64::from_le_bytes(bytes[pos + 1..pos + 9].try_into().unwrap()) as usize;
        out.push((opcode, bytes[pos + 9..pos + 9 + len].to_vec()));
        pos += 9 + len;
        if opcode == 0x02 {
            break;
        }
    }
    out
}

fn exported_topics(bytes: &[u8]) -> Vec<(u16, String)> {
    walk_records(bytes)
        .into_iter()
        .filter(|(opcode, _)| *opcode == 0x04)
        .map(|(_, body)| {
            let id = u16::from_le_bytes(body[0..2].try_into().unwrap());
            let n = u32::from_le_bytes(body[4..8].try_into().unwrap()) as usize;
            (id, String::from_utf8(body[8..8 + n].to_vec()).unwrap())
        })
        .collect()
}

#[test]
fn exported_channels_remain_distinguishable_after_reused_ids() {
    let (mut catalog_io, mut wal_io, engine) = open();
    import_one(&imu_recording(), &mut catalog_io, &mut wal_io, &engine);
    import_one(&gps_recording(), &mut catalog_io, &mut wal_io, &engine);
    let imu = ChannelKey::new("/imu", &[("axis", "x")]).unwrap();
    let gps = ChannelKey::new("/gps", &[("fix", "3d")]).unwrap();
    let channels = [
        McapChannel {
            key: imu.clone(),
            series: SeriesId(0),
        },
        McapChannel {
            key: gps.clone(),
            series: SeriesId(1),
        },
    ];
    let mut recording = Vec::new();
    export_mcap(&mut recording, &engine.snapshot().unwrap(), &channels).unwrap();
    let topics = exported_topics(&recording);
    assert_eq!(topics.len(), 2);
    assert_ne!(topics[0].1, topics[1].1);
    assert_eq!(topics[0].1, "/imu");
    assert_eq!(topics[1].1, "/gps");
    let (mut catalog_io, mut wal_io, imported) = open();
    import_one(&recording, &mut catalog_io, &mut wal_io, &imported);
    let catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    assert_eq!(catalog.get(&imu), Some(SeriesId(0)));
    assert_eq!(catalog.get(&gps), Some(SeriesId(1)));
    assert_eq!(scan_bits(&imported, SeriesId(0)), expected_imu());
    assert_eq!(scan_bits(&imported, SeriesId(1)), expected_gps());
}
