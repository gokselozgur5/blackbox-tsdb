use blackbox_cli::IngestSample;
use blackbox_wal::{Sample, SeriesId};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

fn fixture() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "blackbox-speed-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    dir
}

#[test]
fn speed_fixture_creates_an_isolated_directory() {
    let dir = fixture();
    assert!(dir.is_dir());
    fs::remove_dir_all(dir).unwrap();
}

fn records(series: u32, start: i64, count: i64) -> Vec<IngestSample> {
    let mut out = Vec::new();
    for t_ns in start..start + count {
        for id in 0..series {
            out.push(IngestSample {
                series: SeriesId(id),
                sample: Sample {
                    t_ns,
                    value: t_ns as f64,
                },
            });
        }
    }
    out
}

#[test]
fn speed_records_cover_each_series_and_timestamp() {
    let built = records(2, 4, 3);
    assert_eq!(built.len(), 6);
    assert_eq!(built[0].series, SeriesId(0));
    assert_eq!(built[0].sample.t_ns, 4);
    assert_eq!(built[5].series, SeriesId(1));
    assert_eq!(built[5].sample.t_ns, 6);
}

fn report_header() {
    let compiler = std::process::Command::new(option_env!("RUSTC").unwrap_or("rustc"))
        .arg("--version")
        .output()
        .expect("rustc --version");
    assert!(compiler.status.success(), "rustc --version failed");
    println!(
        "compiler={}",
        std::str::from_utf8(&compiler.stdout).unwrap().trim()
    );
    println!("target={}-{}", std::env::consts::ARCH, std::env::consts::OS);
}

#[test]
fn speed_report_includes_compiler_and_target() {
    report_header();
}
