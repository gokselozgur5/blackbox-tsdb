use blackbox_engine::crash_reduce::{
    file_dependencies_hold, reduce_crash_schedule, replay_crash_schedule, CrashEvent,
    FailureSignature,
};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "blackbox-crash-reduce-{}-{}-{sequence}",
            std::process::id(),
            nonce.as_nanos()
        ));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn disposable_fixture_starts_empty_and_is_removed() {
    let path = {
        let fixture = Fixture::new();
        assert!(fixture.0.is_dir());
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 0);
        fixture.0.clone()
    };
    assert!(!path.exists());
}

const EXPECTED_BY_ORACLE: &[u8] = b"oracle-mismatch";

fn inconsistent_oracle(root: &Path, events: &[CrashEvent]) -> Option<FailureSignature> {
    let live = replay_crash_schedule(root, events).ok()?;
    let observed = live.get("data.wal").cloned().unwrap_or_default();
    if observed.as_slice() != EXPECTED_BY_ORACLE {
        Some(FailureSignature {
            kind: "oracle-mismatch".into(),
            observed,
        })
    } else {
        None
    }
}

#[test]
fn inconsistent_oracle_retains_the_observed_bytes() {
    let fixture = Fixture::new();
    let events = [CrashEvent::Write {
        path: "data.wal".into(),
        bytes: b"acked-sample".to_vec(),
    }];
    let signature = inconsistent_oracle(&fixture.0, &events).unwrap();
    assert_eq!(signature.kind, "oracle-mismatch");
    assert_eq!(signature.observed, b"acked-sample");
    assert_eq!(
        fs::read(fixture.0.join("data.wal")).unwrap(),
        b"acked-sample"
    );
}

fn write(path: &str, bytes: &[u8]) -> CrashEvent {
    CrashEvent::Write {
        path: path.into(),
        bytes: bytes.to_vec(),
    }
}

#[test]
fn reduces_irrelevant_events_while_the_inconsistent_oracle_still_fails() {
    let original = [
        write("noise.wal", b"noise"),
        CrashEvent::Sync {
            path: "noise.wal".into(),
        },
        write("data.wal", b"acked-sample"),
        CrashEvent::Sync {
            path: "data.wal".into(),
        },
        CrashEvent::Crash,
        CrashEvent::Recover,
        CrashEvent::Read {
            path: "data.wal".into(),
        },
        write("unused.seg", b"unused"),
    ];
    let start = Fixture::new();
    let before = inconsistent_oracle(&start.0, &original).expect("oracle must fail");
    let reduced = reduce_crash_schedule(&original, |events| {
        let replay = Fixture::new();
        inconsistent_oracle(&replay.0, events)
    })
    .expect("failing schedule");
    assert!(reduced.events.len() < original.len());
    assert_eq!(reduced.signature, before);
    assert!(reduced
        .events
        .iter()
        .any(|event| matches!(event, CrashEvent::Write { path, .. } if path == "data.wal")));
}

#[test]
fn keeps_file_dependencies_and_replays_the_original_failure_signature() {
    let original_bytes = b"acked-sample";
    let original = [
        write("noise.wal", b"noise"),
        CrashEvent::Sync {
            path: "noise.wal".into(),
        },
        CrashEvent::Read {
            path: "noise.wal".into(),
        },
        write("data.wal", original_bytes),
        CrashEvent::Sync {
            path: "data.wal".into(),
        },
        CrashEvent::Crash,
        CrashEvent::Recover,
        CrashEvent::Read {
            path: "data.wal".into(),
        },
    ];
    let start = Fixture::new();
    let before = inconsistent_oracle(&start.0, &original).expect("oracle must fail");
    let retained = fs::read(start.0.join("data.wal")).unwrap();
    let reduced = reduce_crash_schedule(&original, |events| {
        let replay = Fixture::new();
        inconsistent_oracle(&replay.0, events)
    })
    .expect("failing schedule");
    assert!(file_dependencies_hold(&reduced.events));
    let replay = Fixture::new();
    let after = inconsistent_oracle(&replay.0, &reduced.events).expect("replay must fail");
    assert_eq!(after, before);
    assert_eq!(reduced.signature, before);
    assert_eq!(retained, original_bytes);
    assert_eq!(fs::read(replay.0.join("data.wal")).unwrap(), retained);
}

#[test]
fn crash_drops_unsynced_writes_from_the_durable_image() {
    let fixture = Fixture::new();
    let events = [write("data.wal", b"acked-sample"), CrashEvent::Crash];
    let live = replay_crash_schedule(&fixture.0, &events).unwrap();
    assert!(!live.contains_key("data.wal"));
    assert!(!fixture.0.join("data.wal").exists());
}

#[test]
fn crash_clears_unsynced_file_dependencies() {
    let events = [
        write("data.wal", b"acked-sample"),
        CrashEvent::Crash,
        CrashEvent::Read {
            path: "data.wal".into(),
        },
    ];
    assert!(!file_dependencies_hold(&events));
}
