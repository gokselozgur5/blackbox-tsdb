use blackbox_wal::{AppendIo, LockedWal};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

// A spawned child briefly shares open handles, which would keep a dropped lock held.
static SPAWN: Mutex<()> = Mutex::new(());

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

#[test]
fn a_dropped_owner_frees_the_log() {
    let _guard = SPAWN.lock().unwrap();
    let path = temp_log("dropped");
    drop(LockedWal::lock(open(&path)).unwrap());
    LockedWal::try_lock(open(&path)).unwrap();
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn an_exited_process_frees_the_log() {
    const CHILD_LOG: &str = "BLACKBOX_EXCLUSIVE_CHILD_LOG";
    const LOCKED: i32 = 23;
    if let Some(path) = std::env::var_os(CHILD_LOG) {
        let _owner = LockedWal::try_lock(open(Path::new(&path))).unwrap();
        std::process::exit(LOCKED);
    }
    let _guard = SPAWN.lock().unwrap();
    let path = temp_log("exited");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "an_exited_process_frees_the_log"])
        .env(CHILD_LOG, &path)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(LOCKED));
    LockedWal::try_lock(open(&path)).unwrap();
    std::fs::remove_file(&path).unwrap();
}
