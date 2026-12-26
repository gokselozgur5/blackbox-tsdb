#![forbid(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::process::ExitCode;

use blackbox_cli::{
    inspect_segment, inspect_segment_json, inspect_wal, inspect_wal_json, preview_retention,
    stream_range, trace_view, InspectError, RangeError, SegmentInspectError,
};
use blackbox_engine::retention::RetentionPolicy;
use blackbox_wal::SeriesId;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|command| command == "range") {
        return run_range(&args[1..]);
    }
    if args.first().is_some_and(|command| command == "view") {
        return run_view(&args[1..]);
    }
    if args.first().is_some_and(|command| command == "plan") {
        return run_plan(&args[1..]);
    }
    let [command, format, path, rest @ ..] = args.as_slice() else {
        return usage();
    };
    let json = match rest {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => return usage(),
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
        return report_segment(path, &bytes, json);
    }
    let inspect = if json { inspect_wal_json } else { inspect_wal };
    match inspect(&bytes, io::stdout().lock()) {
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

fn report_segment(path: &Path, bytes: &[u8], json: bool) -> ExitCode {
    let inspect = if json {
        inspect_segment_json
    } else {
        inspect_segment
    };
    match inspect(bytes, io::stdout().lock()) {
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
    let out = io::stdout().lock();
    finish(stream_range(
        Path::new(&args[0]),
        start_ns,
        end_ns,
        &channels,
        out,
    ))
}

fn run_view(args: &[OsString]) -> ExitCode {
    let [dir, start, end, columns, ids @ ..] = args else {
        return usage();
    };
    let columns = columns.to_str().and_then(|value| value.parse().ok());
    let series: Option<Vec<_>> = ids.iter().map(|id| parse_u32(id).map(SeriesId)).collect();
    let (Some(start_ns), Some(end_ns), Some(columns), Some(series)) =
        (parse_i64(start), parse_i64(end), columns, series)
    else {
        return usage();
    };
    if series.is_empty() {
        return usage();
    }
    let out = io::stdout().lock();
    finish(trace_view(
        Path::new(dir),
        &series,
        start_ns,
        end_ns,
        columns,
        out,
    ))
}

fn run_plan(args: &[OsString]) -> ExitCode {
    let [dir, now, limits @ ..] = args else {
        return usage();
    };
    let (Some(now_ns), Some(policy)) = (parse_i64(now), parse_policy(limits)) else {
        return usage();
    };
    match preview_retention(Path::new(dir), policy, now_ns, io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cannot preview retention: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Reads one or both limits, each given at most once.
fn parse_policy(args: &[OsString]) -> Option<RetentionPolicy> {
    let mut policy = RetentionPolicy::default();
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return None;
        };
        let limit = match flag.to_str()? {
            "--max-age" => &mut policy.max_age_ns,
            "--max-bytes" => &mut policy.max_bytes,
            _ => return None,
        };
        if limit.replace(value.to_str()?.parse().ok()?).is_some() {
            return None;
        }
    }
    (!args.is_empty()).then_some(policy)
}

fn finish(result: Result<(), RangeError>) -> ExitCode {
    match result {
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
    eprintln!("Usage: blackbox-cli inspect wal <path> [--json]");
    eprintln!("       blackbox-cli inspect segment <path> [--json] (read-only; verifies CRC-32C)");
    eprintln!("       --json emits one JSON object per line with decimal timestamp strings");
    eprintln!("       blackbox-cli range <dir> <start_ns> <end_ns> <series>...");
    eprintln!("       blackbox-cli view <dir> <start_ns> <end_ns> <columns> <series>...");
    eprintln!("       blackbox-cli plan <dir> <now_ns> [--max-age <ns>] [--max-bytes <n>]");
    eprintln!("       plan needs at least one limit and only reads; no file is changed");
    ExitCode::from(2)
}
