use blackbox_segment::{blocks, directory::DirectoryEntry};
use blackbox_wal::crc32c;
use std::{fs, path::Path, path::PathBuf, process::Command, process::Output};

/// A sealed image that holds one sample at `t_ns`.
fn image(t_ns: i64) -> Vec<u8> {
    let (series_id, value) = (blocks::SeriesId(1), 1.0);
    let block = blocks::encode_block(series_id, &[blocks::Sample { t_ns, value }]).unwrap();
    let mut image = b"BSEG\x01\x00\x00\x00".to_vec();
    image.extend([t_ns.to_le_bytes(), t_ns.to_le_bytes()].concat());
    image.extend(1u32.to_le_bytes());
    image.extend(crc32c(&image).to_le_bytes());
    let (offset, len) = (image.len() as u32, block.len() as u32);
    image.extend(block);
    let entry = DirectoryEntry {
        series_id,
        sample_count: 1,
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
    let dir = std::env::temp_dir().join(format!(
        "blackbox-plan-limits-{name}-{}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a.seg"), image(1)).unwrap();
    fs::write(dir.join("b.seg"), image(10)).unwrap();
    dir
}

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

#[test]
fn both_limits_label_each_segment_with_the_limit_that_selects_it() {
    let dir = store("both");
    let line = |name: &str, reason: &str, t_ns: i64| {
        let (path, bytes) = (dir.join(name), image(t_ns).len());
        let path = path.display();
        format!("segment path={path} reason={reason} bytes={bytes}\n")
    };
    let selected = line("a.seg", "age", 1) + &line("b.seg", "size", 10);
    let expected = selected + "total retained_bytes=0\n";
    let (age, size) = (["--max-age", "5"], ["--max-bytes", "1"]);
    for limits in [[age, size], [size, age]] {
        let output = plan(&dir, limits.as_flattened());
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
    fs::remove_dir_all(dir).unwrap();
}
