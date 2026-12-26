use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;

use blackbox_cli::{
    inspect_segment, inspect_segment_json, inspect_wal, inspect_wal_json, stream_range, trace_view,
    InspectError, RangeError, SegmentInspectError,
};
use blackbox_wal::{encode_sample, Sample, SeriesId, WalHeader};

struct FailWrite;

impl Write for FailWrite {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Large enough to hold every report, so only a flush reaches the writer.
fn unflushable() -> BufWriter<FailWrite> {
    BufWriter::with_capacity(4096, FailWrite)
}

/// Check one report function on a valid input and on an empty, invalid one.
macro_rules! check_report {
    ($inspect:ident, $valid:expr, $output:pat, $invalid:pat) => {{
        let valid = &$valid;
        let result = $inspect(valid, unflushable());
        assert!(matches!(result, Err($output)), "{result:?}");
        let mut plain = Vec::new();
        $inspect(valid, &mut plain).unwrap();
        let mut output = BufWriter::new(Vec::new());
        $inspect(valid, &mut output).unwrap();
        assert!(output.buffer().is_empty());
        assert_eq!(output.get_ref(), &plain);
        let result = $inspect(&[], unflushable());
        assert!(matches!(result, Err($invalid)), "{result:?}");
    }};
}

#[test]
fn wal_reports_flush_failures() {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    }
    .encode();
    use InspectError::{InvalidWal, Output};
    check_report!(inspect_wal, header, Output(_), InvalidWal(_));
    check_report!(inspect_wal_json, header, Output(_), InvalidWal(_));
}

/// A valid segment with two single-sample blocks.
const SEGMENT: &str = "
    42534547 01000000 f5ffffff ffffffff 1d000000 00000000 02000000 00348d84
    27e1119f 08000000 01000000 a0000000 40000000 ffffffff ffffff f5 3ff40000 00000000
    a1125bea 03000000 01000000 a0000000 40000000 00000000 0000001d 3ff40000 00000000
    08000000 01000000 f5ffffff ffffffff f5ffffff ffffffff 20000000 24000000
    03000000 01000000 1d000000 00000000 1d000000 00000000 44000000 24000000
    68000000 00000000 b721634b 47455342";

#[test]
fn segment_reports_flush_failures() {
    let digits: Vec<_> = SEGMENT.chars().filter(char::is_ascii_hexdigit).collect();
    let segment: Vec<_> = digits
        .chunks(2)
        .map(|pair| u8::from_str_radix(&String::from_iter(pair), 16).unwrap())
        .collect();
    use SegmentInspectError::{InvalidSegment, Output};
    check_report!(inspect_segment, segment, Output(_), InvalidSegment(_));
    check_report!(inspect_segment_json, segment, Output(_), InvalidSegment(_));
}

/// Create a recording whose head log holds one sample.
fn recording(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("blackbox-flush-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    let mut bytes = header.encode().to_vec();
    let sample = Sample {
        t_ns: 10,
        value: 1.0,
    };
    bytes.extend(encode_sample(SeriesId(1), sample, bytes.len() as u64).unwrap());
    fs::write(dir.join("ingest.wal"), bytes).unwrap();
    dir
}

#[test]
fn range_reports_flush_failures() {
    let dir = recording("range");
    let series = [SeriesId(1)];
    let result = stream_range(&dir, 0, 20, &series, unflushable());
    assert!(matches!(result, Err(RangeError::Output(_))), "{result:?}");
    let mut plain = Vec::new();
    stream_range(&dir, 0, 20, &series, &mut plain).unwrap();
    let mut output = BufWriter::new(Vec::new());
    stream_range(&dir, 0, 20, &series, &mut output).unwrap();
    assert!(output.buffer().is_empty());
    assert_eq!(output.get_ref(), &plain);
    let result = stream_range(&dir, 20, 0, &series, unflushable());
    assert!(
        matches!(result, Err(RangeError::ReversedBounds { .. })),
        "{result:?}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn trace_view_reports_flush_failures() {
    let dir = recording("trace");
    let series = [SeriesId(1)];
    let result = trace_view(&dir, &series, 0, 20, 80, unflushable());
    assert!(matches!(result, Err(RangeError::Output(_))), "{result:?}");
    let mut plain = Vec::new();
    trace_view(&dir, &series, 0, 20, 80, &mut plain).unwrap();
    let mut output = BufWriter::new(Vec::new());
    trace_view(&dir, &series, 0, 20, 80, &mut output).unwrap();
    assert!(output.buffer().is_empty());
    assert_eq!(output.get_ref(), &plain);
    let result = trace_view(&dir, &series, 20, 0, 80, unflushable());
    assert!(
        matches!(result, Err(RangeError::ReversedBounds { .. })),
        "{result:?}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn trace_view_flushes_when_no_series_is_requested() {
    let dir = recording("trace-empty");
    let mut output = BufWriter::new(Vec::new());
    output.write_all(b"title\n").unwrap();
    trace_view(&dir, &[], 0, 9, 80, &mut output).unwrap();
    assert!(output.buffer().is_empty());
    assert_eq!(output.get_ref(), b"title\n");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn trace_view_reports_flush_failure_when_no_series_is_requested() {
    let dir = recording("trace-empty-error");
    let mut output = unflushable();
    output.write_all(b"title\n").unwrap();
    let result = trace_view(&dir, &[], 0, 9, 80, output);
    assert!(matches!(result, Err(RangeError::Output(_))), "{result:?}");
    fs::remove_dir_all(dir).unwrap();
}
