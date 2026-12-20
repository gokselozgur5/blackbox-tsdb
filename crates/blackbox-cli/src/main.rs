#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::ExitCode;

use blackbox_cli::{inspect_segment, inspect_wal, InspectError, SegmentInspectError};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [command, format, path] = args.as_slice() else {
        return usage();
    };
    let is_segment = format == OsStr::new("segment");
    if command != OsStr::new("inspect") || !(is_segment || format == OsStr::new("wal")) {
        return usage();
    }

    let path = Path::new(path);
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("cannot read {}: {error}", path.display());
            return ExitCode::FAILURE;
        }
    };
    if is_segment {
        return report_segment(path, &bytes);
    }
    match inspect_wal(&bytes, io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            match error {
                InspectError::Output(error) => eprintln!("cannot write WAL report: {error}"),
                InspectError::InvalidWal(error) => {
                    eprintln!("invalid WAL {}: {error:?}", path.display());
                }
            }
            ExitCode::FAILURE
        }
    }
}

fn report_segment(path: &Path, bytes: &[u8]) -> ExitCode {
    match inspect_segment(bytes, io::stdout().lock()) {
        Ok(()) => return ExitCode::SUCCESS,
        Err(SegmentInspectError::Output(error)) => {
            eprintln!("cannot write segment report: {error}")
        }
        Err(SegmentInspectError::InvalidSegment(error)) => {
            eprintln!("invalid segment {}: {error}", path.display());
        }
    }
    ExitCode::FAILURE
}

fn parse_i64(value: &OsStr) -> Option<i64> {
    value.to_str()?.parse().ok()
}

fn parse_u32(value: &OsStr) -> Option<u32> {
    value.to_str()?.parse().ok()
}

fn usage() -> ExitCode {
    eprintln!("Usage: blackbox-cli inspect wal <path>");
    eprintln!("       blackbox-cli inspect segment <path> (read-only; verifies CRC-32C)");
    eprintln!("       blackbox-cli range <dir> <start_ns> <end_ns> <series>...");
    ExitCode::from(2)
}
