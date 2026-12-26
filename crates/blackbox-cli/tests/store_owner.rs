use blackbox_cli::{IngestSample, IngestStore};
use blackbox_wal::{Sample, SeriesId};
use std::{fs, io, sync::mpsc, thread, time::Duration};

// Keep this binary free of spawns: a child briefly shares open handles.
#[test]
fn a_second_open_is_refused_until_the_first_store_is_dropped() {
    let dir = std::env::temp_dir().join(format!("blackbox-owner-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut first = IngestStore::open(&dir).unwrap();
    let (sender, receiver) = mpsc::channel();
    let again = dir.clone();
    thread::spawn(move || sender.send(IngestStore::open(&again).map(drop)));
    let error = receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("the second open did not return")
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    let message = error.to_string();
    let expected = "another process or store has the ingest log open";
    assert!(message.contains(expected), "{message}");

    let sample = IngestSample {
        series: SeriesId(1),
        sample: Sample {
            t_ns: 5,
            value: 1.5,
        },
    };
    first.append(sample).unwrap();
    drop(first);
    let reopened = IngestStore::open(&dir).unwrap();
    assert_eq!(reopened.accepted(), [sample]);
    drop(reopened);
    fs::remove_dir_all(dir).unwrap();
}
