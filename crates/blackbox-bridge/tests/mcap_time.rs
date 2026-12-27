use blackbox_bridge::mcap_time::{
    export_mcap_retaining_clocks, import_mcap_retaining_clocks, McapTimeError, QueryClock,
    QUERY_CLOCK,
};
use blackbox_bridge::mcapin::McapInError;
use blackbox_bridge::mcapout::{McapChannel, McapOutError};
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{
    AppendIo, ChannelKey, RepairIo, SeriesCatalog, SeriesId, WalAppender, WalHeader,
};
use std::io::{self, BufWriter, Write};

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

fn reversed_clocks() -> Vec<u8> {
    let mut data = schema();
    data.extend(channel());
    data.extend(message(100, 300, 1.25));
    data.extend(message(200, 50, -0.0));
    finish(data)
}

fn message_clocks(bytes: &[u8]) -> Vec<(u64, u64)> {
    let mut pos = 8usize;
    let mut clocks = Vec::new();
    while pos + 9 <= bytes.len() {
        let opcode = bytes[pos];
        let len = u64::from_le_bytes(bytes[pos + 1..pos + 9].try_into().unwrap()) as usize;
        let body = &bytes[pos + 9..pos + 9 + len];
        if opcode == 0x05 {
            let log_time = u64::from_le_bytes(body[6..14].try_into().unwrap());
            let publish_time = u64::from_le_bytes(body[14..22].try_into().unwrap());
            clocks.push((log_time, publish_time));
        }
        pos += 9 + len;
        if opcode == 0x02 {
            break;
        }
    }
    clocks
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

fn imu_channel() -> McapChannel {
    McapChannel {
        key: ChannelKey::new("/imu", &[("axis", "x")]).unwrap(),
        series: SeriesId(0),
    }
}

#[test]
fn round_trips_messages_whose_publish_and_recording_order_differ() {
    let recording = reversed_clocks();
    assert_eq!(message_clocks(&recording), vec![(100, 300), (200, 50)]);
    let (mut catalog_io, mut wal_io, engine) = open();
    let clocks = {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mcap_retaining_clocks(recording.as_slice(), &mut catalog, &engine, &mut wal)
            .unwrap()
            .1
    };
    let channels = [imu_channel()];
    let mut exported = Vec::new();
    export_mcap_retaining_clocks(
        &mut exported,
        &engine.snapshot().unwrap(),
        &channels,
        &clocks,
    )
    .unwrap();
    let clocks_out = message_clocks(&exported);
    assert_eq!(clocks_out, vec![(100, 300), (200, 50)]);
    let publish_order: Vec<u64> = {
        let mut rows = clocks_out.clone();
        rows.sort_by_key(|(_, publish)| *publish);
        rows.into_iter().map(|(log, _)| log).collect()
    };
    assert_eq!(publish_order, vec![200, 100]);
}

#[test]
fn preserves_both_clocks_and_labels_the_query_timestamp() {
    assert_eq!(QUERY_CLOCK, QueryClock::LogTime);
    let mut data = schema();
    data.extend(channel());
    data.extend(message(100, 1 << 63, 1.25));
    let recording = finish(data);
    let (mut catalog_io, mut wal_io, engine) = open();
    let clocks = {
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mcap_retaining_clocks(recording.as_slice(), &mut catalog, &engine, &mut wal)
            .unwrap()
            .1
    };
    let samples = engine
        .snapshot()
        .unwrap()
        .scan(SeriesId(0), i64::MIN, i64::MAX)
        .unwrap();
    assert_eq!(samples[0].t_ns, 100);
    assert_eq!(clocks[0].log_time, 100);
    assert_eq!(clocks[0].publish_time, 1 << 63);
    let mut exported = Vec::new();
    export_mcap_retaining_clocks(
        &mut exported,
        &engine.snapshot().unwrap(),
        &[imu_channel()],
        &clocks,
    )
    .unwrap();
    assert_eq!(message_clocks(&exported), vec![(100, 1 << 63)]);
}

struct FailingWriter;

impl Write for FailingWriter {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("write failed"))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn reports_a_write_failure_hidden_by_a_buffer() {
    let engine = Engine::new(Head::new(4, 8));
    let mut output = BufWriter::with_capacity(1 << 16, FailingWriter);
    let result = export_mcap_retaining_clocks(&mut output, &engine.snapshot().unwrap(), &[], &[]);
    assert_eq!(result, Err(McapTimeError::Export(McapOutError::Io)));
}

#[test]
fn leaves_nothing_buffered_after_a_successful_export() {
    let engine = Engine::new(Head::new(4, 8));
    let mut output = BufWriter::with_capacity(1 << 16, Vec::new());
    export_mcap_retaining_clocks(&mut output, &engine.snapshot().unwrap(), &[], &[]).unwrap();
    assert!(output.buffer().is_empty());
    assert!(!output.get_ref().is_empty());
}

#[test]
fn a_chunk_inside_a_chunk_is_refused_by_the_clock_reader() {
    let mut inner = schema();
    inner.extend(channel());
    inner.extend(message(100, 100, 1.25));
    let count = |data: Vec<u8>| {
        let (mut catalog_io, mut wal_io, engine) = open();
        let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
        let mut wal = WalAppender::open(&mut wal_io).unwrap();
        import_mcap_retaining_clocks(finish(data).as_slice(), &mut catalog, &engine, &mut wal)
            .map(|(count, _)| count)
    };
    assert_eq!(count(chunk(&inner, 100, 100)), Ok(1));
    let mut nested = chunk(&chunk(&inner, 100, 100), 100, 100);
    nested.extend(record(0x05, &[0u8; 3]));
    assert_eq!(
        count(nested),
        Err(McapTimeError::Import(McapInError::Malformed))
    );
}
