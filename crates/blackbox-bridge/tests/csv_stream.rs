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

const CHANNEL: &str = "imu,\"ax\"\n\u{03b2}";
const FIXTURE: &str = concat!(
    "channel,t_ns,value\r\n",
    "\"imu,\"\"ax\"\"\n\u{03b2}\",1700000000000000000,1.25\r\n",
    "plain,2,-0.0\r\n",
);

fn expected() -> Vec<(u32, i64, u64)> {
    vec![
        (1, 1_700_000_000_000_000_000, 1.25f64.to_bits()),
        (2, 2, (-0.0f64).to_bits()),
    ]
}

fn schema() -> CsvSchema {
    let mut schema = CsvSchema::new();
    schema.insert(CHANNEL, SeriesId(1));
    schema.insert("plain", SeriesId(2));
    schema
}

fn import_read<R: io::Read>(input: R) -> (Engine, Result<usize, CsvInError>) {
    let (mut backend, engine) = open();
    let schema = schema();
    let result = {
        let mut wal = WalAppender::open(&mut backend).unwrap();
        import_csv(input, &schema, &engine, &mut wal)
    };
    (engine, result)
}

struct SplitRead<'a> {
    data: &'a [u8],
    split: usize,
    pos: usize,
}

impl io::Read for SplitRead<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.data.len() || buf.is_empty() {
            return Ok(0);
        }
        let end = if self.pos < self.split {
            self.split.min(self.data.len())
        } else {
            self.data.len()
        };
        let n = (end - self.pos).min(buf.len());
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

fn recovered(engine: &Engine) -> Vec<(u32, i64, u64)> {
    let snap = engine.snapshot().unwrap();
    let mut out = Vec::new();
    for series in [SeriesId(1), SeriesId(2)] {
        for sample in snap.scan(series, i64::MIN, i64::MAX).unwrap() {
            out.push((series.0, sample.t_ns, sample.value.to_bits()));
        }
    }
    out
}

#[test]
fn quoted_fixture_recovers_independent_records() {
    let (engine, result) = import_read(FIXTURE.as_bytes());
    assert_eq!(result.unwrap(), 2);
    assert_eq!(recovered(&engine), expected());
}

#[test]
fn fixture_keeps_quotes_newline_utf8_and_crlf() {
    assert!(FIXTURE.as_bytes().windows(2).any(|pair| pair == b"\r\n"));
    assert!(FIXTURE.contains("\"\""));
    assert!(FIXTURE.contains('\n') && FIXTURE.contains('\u{03b2}'));
    assert_eq!(schema().series(CHANNEL), Some(SeriesId(1)));
    assert_eq!(expected().len(), 2);
}

fn import_split(data: &[u8], split: usize) -> (Engine, Result<usize, CsvInError>) {
    import_read(SplitRead {
        data,
        split,
        pos: 0,
    })
}

#[test]
fn every_split_recovers_the_same_logical_records() {
    let data = FIXTURE.as_bytes();
    let want = expected();
    for split in 0..=data.len() {
        let (engine, result) = import_split(data, split);
        let got = recovered(&engine);
        if result.as_ref().ok().copied() != Some(2) || got != want {
            panic!(
                "smallest failing split {split} of {}: result {result:?} recovered {got:?} expected {want:?}",
                data.len()
            );
        }
    }
}

fn unmatched_input() -> String {
    let mut input = String::from(FIXTURE);
    input.push_str("\"plain,3,1.0");
    input
}

fn unmatched_quote_row(input: &str) -> usize {
    let offset = input.rfind('"').expect("unmatched quote");
    input.as_bytes()[..offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

#[test]
fn unmatched_quote_reports_physical_source() {
    let input = unmatched_input();
    let data = input.as_bytes();
    let physical = unmatched_quote_row(&input);
    assert_eq!(physical, 5);
    let want = expected();
    for split in 0..=data.len() {
        let row = unmatched_quote_row(&input);
        assert_eq!(row, physical);
        let (engine, result) = import_split(data, split);
        let got = recovered(&engine);
        if result != Err(CsvInError::Malformed { row: 4 }) || got != want {
            panic!(
                "smallest failing split {split} of {}: result {result:?} recovered {got:?} expected physical {row} malformed 4 prefix {want:?}",
                data.len()
            );
        }
    }
}
