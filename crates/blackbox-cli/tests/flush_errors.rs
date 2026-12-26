use std::io::{self, BufWriter, Write};

use blackbox_cli::{inspect_wal, inspect_wal_json, InspectError};
use blackbox_wal::WalHeader;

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
        let valid = $valid;
        let result = $inspect(&valid, unflushable());
        assert!(matches!(result, Err($output)), "{result:?}");
        let mut plain = Vec::new();
        $inspect(&valid, &mut plain).unwrap();
        let mut output = BufWriter::new(Vec::new());
        $inspect(&valid, &mut output).unwrap();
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
