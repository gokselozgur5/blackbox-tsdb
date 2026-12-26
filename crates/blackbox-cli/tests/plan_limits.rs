use std::{path::Path, process::Command, process::Output};

fn plan(dir: &Path, limits: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_blackbox-cli"))
        .args(["plan", dir.to_str().unwrap(), "10"])
        .args(limits)
        .output()
        .unwrap()
}

#[test]
fn missing_or_repeated_limit_is_a_usage_error() {
    // Arguments are rejected before the directory is read.
    let dir = std::env::temp_dir();
    for limits in [&[][..], &["--max-age", "5", "--max-age", "6"]] {
        assert_eq!(plan(&dir, limits).status.code(), Some(2), "{limits:?}");
    }
}
