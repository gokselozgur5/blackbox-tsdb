use blackbox_wal::{AppendIo, LockedWal};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

fn temp_log(name: &str) -> PathBuf {
    let file = format!("blackbox-exclusive-{name}-{}", std::process::id());
    let path = std::env::temp_dir().join(file);
    let _ = std::fs::remove_file(&path);
    File::create_new(&path).unwrap();
    path
}

fn open(path: &Path) -> File {
    let mut options = OpenOptions::new();
    options.read(true).append(true).open(path).unwrap()
}

#[test]
fn a_second_handle_is_refused_and_the_first_keeps_appending() {
    let path = temp_log("held");
    let mut owner = LockedWal::lock(open(&path)).unwrap();
    let second = LockedWal::try_lock(open(&path));
    assert!(matches!(second, Err(TryLockError::WouldBlock)));
    assert_eq!(owner.write_at_end(&[7]).unwrap(), 1);
    drop(owner);
    std::fs::remove_file(&path).unwrap();
}
