use blackbox_cli::{IngestSample, IngestStore};
use blackbox_wal::{SeriesId, WalFrame, WalHeader};
use std::{fs, io};

fn one_sample_log() -> Vec<u8> {
    let header = WalHeader {
        flags: 0,
        created_ns: 1,
    };
    let mut bytes = header.encode().to_vec();
    let sample = WalFrame {
        series: SeriesId(1),
        t_ns: 100,
        payload: &[0; 8],
    };
    bytes.extend(sample.encode(16).unwrap());
    bytes
}

/// Opens a store on `bytes` and returns the result with the log left behind.
fn open_log(name: &str, bytes: &[u8]) -> (io::Result<Vec<IngestSample>>, Vec<u8>) {
    let dir = std::env::temp_dir().join(format!("blackbox-marks-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("ingest.wal");
    fs::write(&path, bytes).unwrap();
    let opened = IngestStore::open(&dir).map(|store| store.accepted().to_vec());
    let after = fs::read(&path).unwrap();
    fs::remove_dir_all(dir).unwrap();
    (opened, after)
}

#[test]
fn opens_a_log_without_seal_marks() {
    let (opened, _) = open_log("plain", &one_sample_log());
    let accepted = opened.unwrap();
    assert_eq!(accepted.len(), 1);
    assert_eq!(accepted[0].series, SeriesId(1));
    assert_eq!(accepted[0].sample.t_ns, 100);
}
