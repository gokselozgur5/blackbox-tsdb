use blackbox_engine::crash_reduce::{replay_crash_schedule, CrashEvent, FailureSignature};
use std::fs;
use std::path::Path;
#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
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
    assert_eq!(fs::read(fixture.0.join("data.wal")).unwrap(), b"acked-sample");
}
