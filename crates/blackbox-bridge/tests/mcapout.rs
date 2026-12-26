use blackbox_bridge::mcapin::import_mcap;
use blackbox_bridge::mcapout::{export_mcap, McapChannel, McapOutError};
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

fn message_times(bytes: &[u8]) -> Vec<(u16, u64)> {
    let mut pos = 8usize;
    let mut times = Vec::new();
    while pos + 9 <= bytes.len() {
        let opcode = bytes[pos];
        let len = u64::from_le_bytes(bytes[pos + 1..pos + 9].try_into().unwrap()) as usize;
        let body = &bytes[pos + 9..pos + 9 + len];
        if opcode == 0x05 {
            let channel = u16::from_le_bytes(body[0..2].try_into().unwrap());
            let log_time = u64::from_le_bytes(body[6..14].try_into().unwrap());
            times.push((channel, log_time));
        }
        pos += 9 + len;
        if opcode == 0x02 {
            break;
        }
    }
    times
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
    assert_eq!(message_times(&recording), vec![(2, 10), (1, 20), (1, 30)]);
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

#[test]
fn empty_recording_is_valid_mcap() {
    let (_wal_io, engine) = open();
    let mut recording = Vec::new();
    let n = export_mcap(&mut recording, &engine.snapshot().unwrap(), &[]).unwrap();
    assert_eq!(n, 0);
    assert_eq!(&recording[..8], b"\x89MCAP0\r\n");
    assert_eq!(&recording[recording.len() - 8..], b"\x89MCAP0\r\n");
    let (_catalog_io, imported) = import_recording(&recording);
    let snap = imported.snapshot().unwrap();
    assert!(snap
        .scan(SeriesId(0), i64::MIN, i64::MAX)
        .unwrap()
        .is_empty());
}

struct FailAfter {
    buf: Vec<u8>,
    limit: usize,
}

impl Write for FailAfter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.buf.len() >= self.limit {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let n = (self.limit - self.buf.len()).min(bytes.len());
        self.buf.extend_from_slice(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn failed_footer_write_is_surfaced_to_the_caller() {
    let (mut wal_io, engine) = open();
    append(&engine, &mut wal_io, 9, 7, 3.5);
    let channels = [McapChannel {
        key: ChannelKey::new("/imu", &[("axis", "x")]).unwrap(),
        series: SeriesId(9),
    }];
    let snap = engine.snapshot().unwrap();
    let mut recording = Vec::new();
    export_mcap(&mut recording, &snap, &channels).unwrap();
    let mut sink = FailAfter {
        buf: Vec::new(),
        limit: recording.len() - 20,
    };
    let err = export_mcap(&mut sink, &snap, &channels).unwrap_err();
    assert_eq!(err, McapOutError::Io);
    let kept = engine
        .snapshot()
        .unwrap()
        .scan(SeriesId(9), i64::MIN, i64::MAX)
        .unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].t_ns, 7);
    assert_eq!(kept[0].value.to_bits(), 3.5f64.to_bits());
}

#[test]
fn unflushable_output_is_not_reported_as_success() {
    let (_wal_io, engine) = open();
    let sink = FailAfter {
        buf: Vec::new(),
        limit: 0,
    };
    let output = BufWriter::with_capacity(4096, sink);
    let result = export_mcap(output, &engine.snapshot().unwrap(), &[]);
    assert_eq!(result, Err(McapOutError::Io));
}

#[test]
fn successful_export_leaves_nothing_buffered() {
    let (_wal_io, engine) = open();
    let snap = engine.snapshot().unwrap();
    let mut expected = Vec::new();
    export_mcap(&mut expected, &snap, &[]).unwrap();
    let mut output = BufWriter::with_capacity(4096, Vec::new());
    export_mcap(&mut output, &snap, &[]).unwrap();
    assert!(output.buffer().is_empty());
    assert_eq!(output.get_ref(), &expected);
}
