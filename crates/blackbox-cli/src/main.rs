#![forbid(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::process::ExitCode;

use blackbox_cli::{
    inspect_segment, inspect_wal, stream_range, InspectError, RangeError, SegmentInspectError,
};
use blackbox_wal::SeriesId;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|command| command == "range") {
        return run_range(&args[1..]);
    }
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

fn run_range(args: &[OsString]) -> ExitCode {
    if args.len() < 4 {
        return usage();
    }
    let Some(start_ns) = parse_i64(&args[1]) else {
        return usage();
    };
    let Some(end_ns) = parse_i64(&args[2]) else {
        return usage();
    };
    let mut channels = Vec::new();
    for arg in &args[3..] {
        let Some(series) = parse_u32(arg) else {
            return usage();
        };
        channels.push(SeriesId(series));
    }
    if start_ns > end_ns {
        eprintln!("{}", RangeError::ReversedBounds { start_ns, end_ns });
        return ExitCode::FAILURE;
    }
    match stream_range(
        Path::new(&args[0]),
        start_ns,
        end_ns,
        &channels,
        io::stdout().lock(),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.is_broken_pipe() => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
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
