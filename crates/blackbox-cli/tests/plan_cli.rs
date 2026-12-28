use blackbox_engine::{
    compaction::plan_compaction, engine::Engine, head::Head, retention::RetentionPolicy,
};
use blackbox_segment::{blocks, directory::DirectoryEntry};
use blackbox_wal::{crc32c, LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};

/// A sealed image that holds one sample at `t_ns`.
fn image(t_ns: i64) -> Vec<u8> {
    image_of(t_ns, &[1.0])
}

/// A sealed image that holds one sample at `t_ns` for each of `values`.
fn image_of(t_ns: i64, values: &[f64]) -> Vec<u8> {
    let series_id = blocks::SeriesId(1);
    let samples: Vec<_> = values
        .iter()
        .map(|&value| blocks::Sample { t_ns, value })
        .collect();
    let block = blocks::encode_block(series_id, &samples).unwrap();
    let mut image = b"BSEG\x01\x00\x00\x00".to_vec();
    image.extend([t_ns.to_le_bytes(), t_ns.to_le_bytes()].concat());
    image.extend(1u32.to_le_bytes());
    image.extend(crc32c(&image).to_le_bytes());
    let (offset, len) = (image.len() as u32, block.len() as u32);
    image.extend(block);
    let entry = DirectoryEntry {
        series_id,
        sample_count: values.len() as u32,
        min_t_ns: t_ns,
        max_t_ns: t_ns,
        offset,
        len,
    };
    let (index, directory) = (image.len() as u64, entry.to_bytes());
    image.extend(directory);
    image.extend(index.to_le_bytes());
    image.extend(crc32c(&directory).to_le_bytes());
    image.extend(b"GESB");
    image
}

/// A directory with `a.seg` (max time 1) and `b.seg` (max time 10).
fn store(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("blackbox-plan-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a.seg"), image(1)).unwrap();
    fs::write(dir.join("b.seg"), image(10)).unwrap();
    dir
}

/// Every file of `dir` with its bytes, in name order.
fn contents(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let entries = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path());
    let mut files: Vec<_> = entries.map(|p| (p.clone(), fs::read(p).unwrap())).collect();
    files.sort();
    files
}

fn preview(dir: &Path, limit: &str, value: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_blackbox-cli"))
        .args(["plan", dir.to_str().unwrap(), "10", limit, value])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Runs real retention on a copy of `dir` and returns the names it removed.
fn execute_on_copy(dir: &Path, policy: RetentionPolicy) -> Vec<String> {
    let copy = dir.with_extension("copy");
    fs::create_dir(&copy).unwrap();
    let mut sealed = Vec::new();
    for name in ["a.seg", "b.seg"] {
        let bytes = fs::read(dir.join(name)).unwrap();
        fs::write(copy.join(name), &bytes).unwrap();
        sealed.push((copy.join(name), bytes));
    }
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    fs::write(copy.join("ingest.wal"), header.encode()).unwrap();
    let file = fs::File::options()
        .read(true)
        .append(true)
        .open(copy.join("ingest.wal"));
    let mut wal = LockedWal::lock(file.unwrap()).unwrap();
    let engine = Engine::recover(Head::default(), sealed, &mut wal).unwrap();
    engine.expire(policy, 10).unwrap();
    engine.retry_retired().unwrap();
    let removed = ["a.seg", "b.seg"]
        .into_iter()
        .filter(|name| !copy.join(name).exists())
        .map(String::from)
        .collect();
    fs::remove_dir_all(copy).unwrap();
    removed
}

#[test]
fn age_preview_names_only_the_expired_segment_and_changes_nothing() {
    let dir = store("age");
    let before = contents(&dir);
    let shown = preview(&dir, "--max-age", "5");
    let expected = format!(
        "segment path={} reason=age bytes={}\ntotal retained_bytes={}\n",
        dir.join("a.seg").display(),
        image(1).len(),
        image(10).len()
    );
    assert_eq!(shown, expected);
    assert_eq!(contents(&dir), before);
    let policy = RetentionPolicy {
        max_age_ns: Some(5),
        max_bytes: None,
    };
    assert_eq!(execute_on_copy(&dir, policy), ["a.seg"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn byte_limit_preview_reports_size_and_matches_execution() {
    let dir = store("size");
    let before = contents(&dir);
    let shown = preview(&dir, "--max-bytes", "1");
    let line = |name: &str, bytes: usize| {
        let path = dir.join(name);
        format!(
            "segment path={} reason=size bytes={bytes}\n",
            path.display()
        )
    };
    let selected = line("a.seg", image(1).len()) + &line("b.seg", image(10).len());
    assert_eq!(shown, selected + "total retained_bytes=0\n");
    assert_eq!(contents(&dir), before);
    let policy = RetentionPolicy {
        max_age_ns: None,
        max_bytes: Some(1),
    };
    assert_eq!(execute_on_copy(&dir, policy), ["a.seg", "b.seg"]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_dangling_segment_link_fails_and_is_named() {
    let dir = store("link");
    std::os::unix::fs::symlink(dir.join("absent"), dir.join("l.seg")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_blackbox-cli"))
        .args(["plan", dir.to_str().unwrap(), "10", "--max-age", "5"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("l.seg"), "{stderr}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_segment_that_disappears_is_listed_again() {
    let dir = store("gone");
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let (staged, segment) = (dir.join("b.tmp"), dir.join("b.seg"));
            while !done.load(Ordering::Relaxed) {
                fs::remove_file(&segment).unwrap();
                // Renamed into place, so no preview reads a half-written image.
                fs::write(&staged, image(10)).unwrap();
                fs::rename(&staged, &segment).unwrap();
            }
        });
        // Stops the writer also when a preview fails its assertion.
        let runs = std::panic::catch_unwind(|| {
            for _ in 0..100 {
                let shown = preview(&dir, "--max-age", "5");
                assert!(shown.matches("a.seg").count() <= 1, "{shown}");
                assert!(shown.matches("b.seg").count() <= 1, "{shown}");
            }
        });
        done.store(true, Ordering::Relaxed);
        runs.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    });
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_preview_leaves_out_compaction_inputs_that_are_still_on_disk() {
    let dir = std::env::temp_dir().join(format!("blackbox-plan-inputs-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    fs::write(dir.join("ingest.wal"), header.encode()).unwrap();
    let mut options = fs::File::options();
    let file = options.read(true).write(true).open(dir.join("ingest.wal"));
    let mut file = LockedWal::lock(file.unwrap()).unwrap();
    let mut wal = WalAppender::open(&mut file).unwrap();
    let engine = Engine::new(Head::new(2, 8));
    for (name, level, value) in [("z.seg", 0, 1.0), ("a.seg", 1, 4.0)] {
        let sample = Sample { t_ns: 2, value };
        engine.append(&mut wal, SeriesId(1), sample).unwrap();
        engine
            .seal_file_at_level(&dir.join(name), image_of(2, &[value]), level)
            .unwrap();
    }
    // The snapshot keeps the inputs on disk.
    let pinned = engine.snapshot().unwrap();
    let inventory = pinned.levels().unwrap();
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    let merged = image_of(2, &[1.0, 4.0]);
    engine
        .compact_file(&pinned, &plan, &dir.join("c.seg"), merged.clone())
        .unwrap();
    assert!(dir.join("a.seg").exists() && dir.join("z.seg").exists());
    assert_eq!(merged.len(), 120);
    let shown = preview(&dir, "--max-bytes", "120");
    assert_eq!(shown, "total retained_bytes=120\n");
    fs::remove_dir_all(dir).unwrap();
}

/// Previews a store whose oldest segments are removed, one after each `pause`.
fn preview_ends_during_removals(name: &str, pause: Duration) {
    let dir = store(name);
    let segments: Vec<_> = (0..6000)
        .map(|n| dir.join(format!("s{n:04}.seg")))
        .collect();
    for segment in &segments {
        fs::write(segment, image(10)).unwrap();
    }
    let done = AtomicBool::new(false);
    let removed = AtomicUsize::new(0);
    let seen = std::thread::scope(|scope| {
        scope.spawn(|| {
            for segment in &segments[..4000] {
                if done.load(Ordering::Relaxed) {
                    break;
                }
                fs::remove_file(segment).unwrap();
                removed.fetch_add(1, Ordering::Relaxed);
                std::thread::sleep(pause);
            }
        });
        // Stops the remover also when the preview fails its assertion.
        let run = std::panic::catch_unwind(|| preview(&dir, "--max-age", "5"));
        let seen = removed.load(Ordering::Relaxed);
        done.store(true, Ordering::Relaxed);
        run.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        seen
    });
    fs::remove_dir_all(dir).unwrap();
    assert!(seen < 4000, "the preview returned after the last removal");
}

#[test]
fn the_preview_ends_while_segments_are_still_being_removed() {
    preview_ends_during_removals("expiry", Duration::from_millis(20));
}

#[test]
fn the_preview_ends_while_segments_are_removed_quickly() {
    preview_ends_during_removals("quick-expiry", Duration::from_millis(5));
}

#[test]
fn a_retired_segment_is_not_counted_by_the_preview() {
    let dir = store("retired");
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    fs::write(dir.join("ingest.wal"), header.encode()).unwrap();
    let file = fs::File::options()
        .read(true)
        .append(true)
        .open(dir.join("ingest.wal"));
    let mut wal = LockedWal::lock(file.unwrap()).unwrap();
    let sealed = ["a.seg", "b.seg"]
        .map(|name| (dir.join(name), fs::read(dir.join(name)).unwrap()))
        .into();
    let engine = Engine::recover(Head::default(), sealed, &mut wal).unwrap();
    let policy = RetentionPolicy {
        max_age_ns: Some(5),
        max_bytes: None,
    };
    assert_eq!(engine.expire(policy, 10).unwrap(), 1);

    let shown = preview(&dir, "--max-age", "5");

    let retained = image(10).len();
    assert_eq!(shown, format!("total retained_bytes={retained}\n"));
    fs::remove_dir_all(dir).unwrap();
}
