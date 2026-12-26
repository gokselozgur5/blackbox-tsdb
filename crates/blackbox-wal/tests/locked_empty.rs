use blackbox_wal::{AppendIo, LockedWal};
use std::fs::OpenOptions;

#[test]
fn an_empty_locked_wal_is_reported_from_its_length() {
    let path = std::env::temp_dir().join(format!("blackbox-locked-empty-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    let mut wal = LockedWal::lock(file).unwrap();
    let before = wal.is_empty().unwrap();
    assert_eq!(wal.write_at_end(&[0]).unwrap(), 1);
    let after = wal.is_empty().unwrap();
    drop(wal);
    std::fs::remove_file(&path).unwrap();
    assert!(before);
    assert!(!after);
}
