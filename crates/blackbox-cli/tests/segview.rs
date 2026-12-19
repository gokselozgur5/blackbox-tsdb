use std::fs;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

fn fixture() -> Vec<u8> {
    // Header, two single-sample blocks in physical order, directory, and footer.
    "42 53 45 47 01 00 00 00 f5 ff ff ff ff ff ff ff 1d 00 00 00 00 00 00 00 02 00 00 00 00 34 8d 84
     27 e1 11 9f 08 00 00 00 01 00 00 00 a0 00 00 00 40 00 00 00 ff ff ff ff ff ff ff f5 3f f4 00 00 00 00 00 00
     a1 12 5b ea 03 00 00 00 01 00 00 00 a0 00 00 00 40 00 00 00 00 00 00 00 00 00 00 1d 3f f4 00 00 00 00 00 00
     08 00 00 00 01 00 00 00 f5 ff ff ff ff ff ff ff f5 ff ff ff ff ff ff ff 20 00 00 00 24 00 00 00
     03 00 00 00 01 00 00 00 1d 00 00 00 00 00 00 00 1d 00 00 00 00 00 00 00 44 00 00 00 24 00 00 00
     68 00 00 00 00 00 00 00 b7 21 63 4b 47 45 53 42"
        .split_ascii_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect()
}

fn inspect(bytes: &[u8]) -> Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("blackbox-segview-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("fixture.seg");
    fs::write(&path, bytes).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_blackbox-cli"))
        .args(["inspect", "segment"])
        .arg(&path)
        .output();
    let after = fs::read(&path);
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(after.unwrap(), bytes);
    output.unwrap()
}

#[test]
fn reports_verified_blocks_in_series_order() {
    let output = inspect(&fixture());
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "segment flags=0 min_t_ns=-11 max_t_ns=29 blocks=2 digest=verified\n\
         block series=3 min_t_ns=29 max_t_ns=29 bytes=68..104 samples=1 digest=verified\n\
         block series=8 min_t_ns=-11 max_t_ns=-11 bytes=32..68 samples=1 digest=verified\n"
    );
}

fn assert_rejected(bytes: &[u8], diagnostic: &str) {
    let output = inspect(bytes);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains(diagnostic), "{stderr}");
}

#[test]
fn rejects_invalid_offsets_without_printing_counts() {
    let mut bytes = fixture();
    bytes[128..132].copy_from_slice(&u32::MAX.to_le_bytes());
    // Restore the directory CRC so validation reaches the overflowing extent.
    bytes[176..180].copy_from_slice(&0x2a51_8f7eu32.to_le_bytes());
    assert_rejected(&bytes, "extent overflows at offset 4294967295");

    let mut bytes = fixture();
    bytes[168..176].copy_from_slice(&u64::MAX.to_le_bytes());
    assert_rejected(&bytes, "invalid segment directory offset");
}

#[test]
fn rejects_corrupt_tags_truncation_and_checksums_before_reporting() {
    let original = fixture();
    for (offset, diagnostic) in [
        (0, "invalid segment header magic"),
        (180, "invalid segment footer magic"),
        (28, "segment header CRC mismatch"),
        (176, "segment directory CRC mismatch"),
        (67, "invalid block at offset 32"),
    ] {
        let mut bytes = original.clone();
        bytes[offset] ^= 1;
        assert_rejected(&bytes, diagnostic);
    }
    assert_rejected(&original[..31], "invalid segment length");
    assert_rejected(&original[..183], "invalid segment footer magic");
}
