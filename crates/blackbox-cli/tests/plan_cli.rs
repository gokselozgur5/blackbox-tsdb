use blackbox_segment::{blocks, directory::DirectoryEntry};
use blackbox_wal::crc32c;
use std::{fs, path::PathBuf, process::Command};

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
    let dir = std::env::temp_dir().join(format!("blackbox-plan-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a.seg"), image(1)).unwrap();
    fs::write(dir.join("b.seg"), image(10)).unwrap();
    dir
}

/// Every file of `dir` with its bytes, in name order.
fn contents(dir: &PathBuf) -> Vec<(PathBuf, Vec<u8>)> {
    let entries = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path());
    let mut files: Vec<_> = entries.map(|p| (p.clone(), fs::read(p).unwrap())).collect();
    files.sort();
    files
}

#[test]
fn age_preview_names_only_the_expired_segment_and_changes_nothing() {
    let dir = store("age");
    let before = contents(&dir);
    let output = Command::new(env!("CARGO_BIN_EXE_blackbox-cli"))
        .args(["plan", dir.to_str().unwrap(), "10", "--max-age", "5"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let expected = format!(
        "segment path={} reason=age bytes={}\ntotal retained_bytes={}\n",
        dir.join("a.seg").display(),
        image(1).len(),
        image(10).len()
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    assert_eq!(contents(&dir), before);
    fs::remove_dir_all(dir).unwrap();
}
