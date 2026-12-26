use blackbox_bridge::csvin::{import_csv, CsvInError, CsvSchema};
use blackbox_bridge::csvout::{export_csv, CsvOutError};
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{AppendIo, RepairIo, Sample, SeriesId, WalAppender, WalHeader};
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

const FIRST: SeriesId = SeriesId(1);
const SECOND: SeriesId = SeriesId(2);
const QUOTED: &str = "imu,\"ax\"\r\nraw";

fn round_trip(rows: &[(SeriesId, i64, u64)]) -> String {
    let replay = rows.iter().map(|&(series, t_ns, bits)| {
        Ok::<_, io::Error>((
            series,
            Sample {
                t_ns,
                value: f64::from_bits(bits),
            },
        ))
    });
    let mut csv = Vec::new();
    let exported = export_csv(&mut csv, replay, |series| match series {
        FIRST => Some(QUOTED),
        SECOND => Some("imu.ay"),
        _ => None,
    })
    .unwrap();
    assert_eq!(exported, rows.len());

    let (mut backend, engine) = open();
    let mut schema = CsvSchema::new();
    schema.insert(QUOTED, FIRST);
    schema.insert("imu.ay", SECOND);
    let mut wal = WalAppender::open(&mut backend).unwrap();
    assert_eq!(
        import_csv(csv.as_slice(), &schema, &engine, &mut wal).unwrap(),
        rows.len()
    );

    let snapshot = engine.snapshot().unwrap();
    for series in [FIRST, SECOND] {
        let actual: Vec<_> = snapshot
            .scan(series, i64::MIN, i64::MAX)
            .unwrap()
            .into_iter()
            .map(|sample| (series, sample.t_ns, sample.value.to_bits()))
            .collect();
        let expected: Vec<_> = rows.iter().copied().filter(|row| row.0 == series).collect();
        assert_eq!(actual, expected);
    }
    String::from_utf8(csv).unwrap()
}

#[test]
fn mixed_replay_reimports_exact_timestamps_series_and_values() {
    let csv = round_trip(&[
        (SECOND, -1, 1.25f64.to_bits()),
        (FIRST, 1_700_000_000_000_000_000, 1),
        (SECOND, 1_700_000_000_000_000_000, 2.5f64.to_bits()),
        (FIRST, 1_700_000_000_000_000_001, 0.1f64.to_bits()),
    ]);
    let first_at_tie = csv.find("raw\",1700000000000000000,").unwrap();
    let second_at_tie = csv.find("imu.ay,1700000000000000000,2.5\n").unwrap();
    assert!(first_at_tie < second_at_tie);
}

#[test]
fn signed_zero_quoted_delimiters_and_exceptional_values_round_trip() {
    let csv = round_trip(&[
        (FIRST, 1, (-0.0f64).to_bits()),
        (FIRST, 2, 0.0f64.to_bits()),
        (SECOND, 3, f64::INFINITY.to_bits()),
        (FIRST, 4, f64::NEG_INFINITY.to_bits()),
        (SECOND, 5, 0x7ff8_0000_0000_0042),
        (FIRST, 6, 0xfff0_0000_0000_0001),
        (SECOND, 7, f64::MAX.to_bits()),
    ]);
    assert!(csv.contains("\"imu,\"\"ax\"\"\r\nraw\",1,-0\n"));
}

#[test]
fn invalid_nan_payload_text_is_rejected() {
    for value in [
        "NaN:",
        "NaN:1",
        "NaN:+ff8000000000001",
        "NaN:3ff0000000000000",
    ] {
        let csv = format!("channel,t_ns,value\nimu.ay,1,{value}\n");
        let (mut backend, engine) = open();
        let mut schema = CsvSchema::new();
        schema.insert("imu.ay", SECOND);
        let mut wal = WalAppender::open(&mut backend).unwrap();
        let result = import_csv(csv.as_bytes(), &schema, &engine, &mut wal);
        assert_eq!(result, Err(CsvInError::Malformed { row: 2 }), "{value}");
    }
}

struct FailWrite;

impl Write for FailWrite {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Row = Result<(SeriesId, Sample), &'static str>;

#[test]
fn unflushable_output_is_not_reported_as_success() {
    let output = BufWriter::with_capacity(64, FailWrite);
    let result = export_csv(output, Vec::<Row>::new(), |_| None);
    assert!(matches!(result, Err(CsvOutError::Io(_))), "{result:?}");
}

#[test]
fn successful_export_leaves_nothing_buffered() {
    let mut output = BufWriter::new(Vec::new());
    export_csv(&mut output, Vec::<Row>::new(), |_| None).unwrap();
    assert!(output.buffer().is_empty());
    assert_eq!(output.get_ref().as_slice(), b"channel,t_ns,value\n");
}

#[test]
fn row_error_is_not_replaced_by_a_flush_error() {
    let output = BufWriter::with_capacity(64, FailWrite);
    let rows: [Row; 1] = [Err("replay")];
    let result = export_csv(output, rows, |_| None);
    assert!(
        matches!(result, Err(CsvOutError::Replay("replay"))),
        "{result:?}"
    );
}
