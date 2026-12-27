use blackbox_bridge::mcapin::{import_mcap, McapInError};
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_segment::{blocks, directory::DirectoryEntry};
use blackbox_wal::{
    crc32c, AppendIo, ChannelKey, RepairIo, Sample, SeriesCatalog, SeriesId, WalAppender, WalHeader,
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
    put_str(&mut header, "mcapin-test");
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

fn chunk(records: &[u8], start: u64, end: u64) -> Vec<u8> {
    let mut body = start.to_le_bytes().to_vec();
    body.extend_from_slice(&end.to_le_bytes());
    body.extend_from_slice(&(records.len() as u64).to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    put_str(&mut body, "");
    body.extend_from_slice(&(records.len() as u64).to_le_bytes());
    body.extend_from_slice(records);
    record(0x06, &body)
}

fn compact_two_channels() -> Vec<u8> {
    let mut inner = schema(1, "f64");
    inner.extend(channel(1, 1, "/imu", "axis", "x"));
    inner.extend(channel(2, 1, "/imu", "axis", "y"));
    inner.extend(message(1, 100, 1.25));
    inner.extend(message(2, 101, -0.0));
    finish(chunk(&inner, 100, 101))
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

#[test]
fn imports_two_channels_sharing_a_schema_with_distinct_metadata() {
    let (mut catalog_io, mut wal_io, engine) = open();
    let recording = compact_two_channels();
    let n = {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mcap(recording.as_slice(), &mut catalog, &engine, &mut wal).unwrap()
    };
    assert_eq!(n, 2);
    let catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    let ax = ChannelKey::new("/imu", &[("axis", "x")]).unwrap();
    let ay = ChannelKey::new("/imu", &[("axis", "y")]).unwrap();
    assert_eq!(catalog.get(&ax), Some(SeriesId(0)));
    assert_eq!(catalog.get(&ay), Some(SeriesId(1)));
    let snap = engine.snapshot().unwrap();
    let xs = snap.scan(SeriesId(0), i64::MIN, i64::MAX).unwrap();
    let ys = snap.scan(SeriesId(1), i64::MIN, i64::MAX).unwrap();
    assert_eq!(xs[0].t_ns, 100);
    assert_eq!(xs[0].value.to_bits(), 1.25f64.to_bits());
    assert_eq!(ys[0].t_ns, 101);
    assert_eq!(ys[0].value.to_bits(), (-0.0f64).to_bits());
}

fn seed(engine: &Engine, wal_io: &mut MemoryWal) {
    let mut wal = WalAppender::open(wal_io).unwrap();
    engine
        .append(
            &mut wal,
            SeriesId(9),
            blackbox_wal::Sample {
                t_ns: 7,
                value: 3.5,
            },
        )
        .unwrap();
}

#[test]
fn missing_schema_is_reported_before_invalid_messages() {
    let (mut catalog_io, mut wal_io, engine) = open();
    seed(&engine, &mut wal_io);
    let mut inner = channel(1, 7, "/imu", "axis", "x");
    inner.extend(message(1, 100, 1.25));
    let recording = finish(chunk(&inner, 100, 100));
    let err = {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mcap(recording.as_slice(), &mut catalog, &engine, &mut wal).unwrap_err()
    };
    assert_eq!(err, McapInError::MissingSchema { schema_id: 7 });
    let snap = engine.snapshot().unwrap();
    let kept = snap.scan(SeriesId(9), i64::MIN, i64::MAX).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].t_ns, 7);
    assert!(snap
        .scan(SeriesId(0), i64::MIN, i64::MAX)
        .unwrap()
        .is_empty());
}

#[test]
fn truncated_chunk_is_reported_before_invalid_messages() {
    let (mut catalog_io, mut wal_io, engine) = open();
    seed(&engine, &mut wal_io);
    let mut header = Vec::new();
    put_str(&mut header, "");
    put_str(&mut header, "mcapin-test");
    let mut recording = b"\x89MCAP0\r\n".to_vec();
    recording.extend(record(0x01, &header));
    recording.push(0x06);
    recording.extend_from_slice(&64u64.to_le_bytes());
    recording.extend_from_slice(&[0u8; 8]);
    let err = {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mcap(recording.as_slice(), &mut catalog, &engine, &mut wal).unwrap_err()
    };
    assert_eq!(err, McapInError::TruncatedChunk);
    let snap = engine.snapshot().unwrap();
    let kept = snap.scan(SeriesId(9), i64::MIN, i64::MAX).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].value.to_bits(), 3.5f64.to_bits());
    assert!(snap
        .scan(SeriesId(0), i64::MIN, i64::MAX)
        .unwrap()
        .is_empty());
}

fn import_fresh(records: Vec<u8>) -> (Result<usize, McapInError>, Option<SeriesId>, usize) {
    let (mut catalog_io, mut wal_io, engine) = open();
    let result = {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mcap(finish(records).as_slice(), &mut catalog, &engine, &mut wal)
    };
    let catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    let key = ChannelKey::new("/imu", &[("axis", "x")]).unwrap();
    let snap = engine.snapshot().unwrap();
    let stored = snap.scan(SeriesId(0), i64::MIN, i64::MAX).unwrap();
    (result, catalog.get(&key), stored.len())
}

#[test]
fn a_message_that_goes_back_in_time_is_reported_before_any_write() {
    let one = channel(1, 1, "/imu", "axis", "x");
    let two = channel(2, 1, "/imu", "axis", "x");
    let single = [schema(1, "f64"), one.clone()].concat();

    let a = [single.clone(), message(1, 200, 1.0), message(1, 100, 2.0)].concat();
    let (result, entry, stored) = import_fresh(a);
    let back = McapInError::OutOfOrder {
        channel_id: 1,
        log_time: 100,
    };
    assert_eq!(result, Err(back));
    assert_eq!((entry, stored), (None, 0));

    let pair = [schema(1, "f64"), one, two].concat();
    let b = [pair, message(1, 200, 1.0), message(2, 100, 2.0)].concat();
    let (result, entry, stored) = import_fresh(b);
    let back = McapInError::OutOfOrder {
        channel_id: 2,
        log_time: 100,
    };
    assert_eq!(result, Err(back));
    assert_eq!((entry, stored), (None, 0));

    let c = [single, message(1, 100, 1.0), message(1, 100, 2.0)].concat();
    assert_eq!(import_fresh(c), (Ok(2), Some(SeriesId(0)), 2));
}

#[test]
fn channels_that_differ_only_in_metadata_are_ordered_apart() {
    let x = channel(1, 1, "/imu", "axis", "x");
    let y = channel(2, 1, "/imu", "axis", "y");
    let pair = [schema(1, "f64"), x, y].concat();
    let records = [pair, message(1, 200, 1.0), message(2, 100, 2.0)].concat();
    assert_eq!(import_fresh(records), (Ok(2), Some(SeriesId(0)), 1));
}

#[test]
fn a_chunk_inside_a_chunk_is_refused_before_any_write() {
    let one = channel(1, 1, "/imu", "axis", "x");
    let inner = [schema(1, "f64"), one, message(1, 100, 1.25)].concat();
    let single = chunk(&inner, 100, 100);
    let nested = chunk(&single, 100, 100);
    assert_eq!(import_fresh(single), (Ok(1), Some(SeriesId(0)), 1));
    let refused = Err(McapInError::Malformed);
    assert_eq!(import_fresh(nested), (refused, None, 0));
}

fn import_into(
    catalog_io: &mut MemoryWal,
    wal_io: &mut MemoryWal,
    engine: &Engine,
    records: &[Vec<u8>],
) -> Result<usize, McapInError> {
    let mut catalog = SeriesCatalog::open(catalog_io).unwrap();
    let mut wal = WalAppender::open(wal_io).unwrap();
    let recording = finish(records.concat());
    import_mcap(recording.as_slice(), &mut catalog, engine, &mut wal)
}

#[test]
fn a_message_older_than_a_stored_sample_is_reported_before_any_write() {
    let imu = |id| channel(id, 1, "/imu", "axis", "x");
    let first = [schema(1, "f64"), imu(1), message(1, 100, 1.0)];
    let gps = channel(1, 1, "/gps", "fix", "3d");
    let pair = [schema(1, "f64"), gps, imu(2), message(1, 200, 1.0)].concat();
    let older = [pair.clone(), message(2, 50, 2.0)];
    let equal = [pair, message(2, 100, 2.0)];
    let (channel_id, log_time) = (2, 50);
    for hidden in [false, true] {
        let (mut log, mut wal, engine) = open();
        assert_eq!(import_into(&mut log, &mut wal, &engine, &first), Ok(1));
        if hidden {
            engine.delete_range(0, 1_000).unwrap();
        }
        let refused = McapInError::OutOfOrder {
            channel_id,
            log_time,
        };
        let result = import_into(&mut log, &mut wal, &engine, &older);
        assert_eq!(result, Err(refused));
        let key = ChannelKey::new("/gps", &[("fix", "3d")]).unwrap();
        assert_eq!(SeriesCatalog::open(&mut log).unwrap().get(&key), None);
        let snap = engine.snapshot().unwrap();
        let stored = snap.scan(SeriesId(1), i64::MIN, i64::MAX).unwrap();
        assert!(stored.is_empty());
        assert_eq!(import_into(&mut log, &mut wal, &engine, &equal), Ok(2));
    }
}

#[test]
fn a_channel_key_that_the_catalog_cannot_store_is_reported_before_any_write() {
    let one = channel(1, 1, "/imu", "axis", "x");
    let with = |len| {
        let long = channel(2, 1, &"t".repeat(len), "axis", "x");
        [schema(1, "f64"), one.clone(), long].concat()
    };
    let refused = Err(McapInError::Catalog);
    assert_eq!(import_fresh(with(65_523)), (refused, None, 0));
    assert_eq!(import_fresh(with(65_522)), (Ok(0), Some(SeriesId(0)), 0));
}

#[test]
fn a_recording_beyond_the_head_limits_is_reported_before_any_write() {
    let imu = |id| channel(id, 1, "/imu", "axis", "x");
    let at = |id, times: std::ops::RangeInclusive<u64>| -> Vec<u8> {
        times.flat_map(|t| message(id, t, 1.0)).collect()
    };
    let full = |channel_id, log_time| McapInError::HeadFull {
        channel_id,
        log_time,
    };
    let single = [schema(1, "f64"), imu(1)].concat();
    let refused = |records, error| assert_eq!(import_fresh(records), (Err(error), None, 0));
    refused([single.clone(), at(1, 1..=9)].concat(), full(1, 9));
    let fits = [single.clone(), at(1, 1..=8)].concat();
    assert_eq!(import_fresh(fits), (Ok(8), Some(SeriesId(0)), 8));
    let pair = [single.clone(), imu(2), at(1, 1..=5), at(2, 6..=10)];
    refused(pair.concat(), full(2, 9));
    let mut many = schema(1, "f64");
    for (id, axis) in (1..).zip(["x", "b", "c", "d", "e"]) {
        many.extend(channel(id, 1, "/imu", "axis", axis));
    }
    many.extend((1..=5).flat_map(|id| message(id, 1, 1.0)));
    refused(many, full(5, 1));

    let (mut log, mut wal, engine) = open();
    let first = [single.clone(), at(1, 1..=5)];
    assert_eq!(import_into(&mut log, &mut wal, &engine, &first), Ok(5));
    let second = [single, at(1, 6..=9)];
    let result = import_into(&mut log, &mut wal, &engine, &second);
    assert_eq!(result, Err(full(1, 9)));
    let snap = engine.snapshot().unwrap();
    let stored = snap.scan(SeriesId(0), i64::MIN, i64::MAX).unwrap();
    assert_eq!(stored.len(), 5);
}

fn x_and_y() -> Vec<u8> {
    let x = channel(1, 1, "/imu", "axis", "x");
    let y = channel(2, 1, "/imu", "axis", "y");
    [schema(1, "f64"), x, y].concat()
}

#[test]
fn a_channel_without_messages_takes_no_series_of_the_head() {
    let (mut log, mut wal, _) = open();
    let engine = Engine::new(Head::new(1, 2));
    let first = [x_and_y(), message(1, 1, 1.0), message(1, 2, 2.0)];
    assert_eq!(import_into(&mut log, &mut wal, &engine, &first), Ok(2));
}

/// Seals the samples of `SeriesId(0)` into a segment image of one block.
fn image(samples: &[Sample]) -> Vec<u8> {
    let block: Vec<_> = samples
        .iter()
        .map(|s| blocks::Sample {
            t_ns: s.t_ns,
            value: s.value,
        })
        .collect();
    let block = blocks::encode_block(blocks::SeriesId(0), &block).unwrap();
    let (min, max) = (samples[0].t_ns, samples[samples.len() - 1].t_ns);
    let mut image = b"BSEG\x01\x00\x00\x00".to_vec();
    image.extend(min.to_le_bytes());
    image.extend(max.to_le_bytes());
    image.extend(1u32.to_le_bytes());
    image.extend(crc32c(&image).to_le_bytes());
    let entry = DirectoryEntry {
        series_id: blocks::SeriesId(0),
        sample_count: samples.len() as u32,
        min_t_ns: min,
        max_t_ns: max,
        offset: image.len() as u32,
        len: block.len() as u32,
    };
    image.extend(block);
    let index_offset = image.len() as u64;
    let directory = entry.to_bytes();
    image.extend(directory);
    image.extend(index_offset.to_le_bytes());
    image.extend(crc32c(&directory).to_le_bytes());
    image.extend(b"GESB");
    image
}

#[test]
fn a_sealed_series_has_full_room_in_the_head() {
    let (mut log, mut wal, _) = open();
    let engine = Engine::new(Head::new(1, 2));
    let first = [x_and_y(), message(1, 1, 1.0), message(1, 2, 2.0)];
    assert_eq!(import_into(&mut log, &mut wal, &engine, &first), Ok(2));

    let samples = engine.snapshot().unwrap().scan(SeriesId(0), 0, 9).unwrap();
    let (_, mut wal, _) = open();
    let engine = Engine::reopen(Head::new(1, 2), vec![image(&samples)], &wal.0).unwrap();
    let second = [x_and_y(), message(1, 3, 3.0), message(1, 4, 4.0)];
    assert_eq!(import_into(&mut log, &mut wal, &engine, &second), Ok(2));

    let third = [x_and_y(), message(2, 5, 5.0)];
    let full = McapInError::HeadFull {
        channel_id: 2,
        log_time: 5,
    };
    assert_eq!(import_into(&mut log, &mut wal, &engine, &third), Err(full));
}
