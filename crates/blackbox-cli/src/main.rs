#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::ExitCode;

use blackbox_cli::{inspect_wal, InspectError};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [command, format, path] = args.as_slice() else {
        return usage();
    };
    if command != OsStr::new("inspect") || format != OsStr::new("wal") {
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

fn usage() -> ExitCode {
    eprintln!("Usage: blackbox-cli inspect wal <path>");
    ExitCode::from(2)
}
