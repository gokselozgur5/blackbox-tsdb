#![cfg(unix)]
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone)]
struct Inode {
    live: Vec<u8>,
    durable: Option<Vec<u8>>,
}

#[derive(Clone, Default)]
struct DirectoryModel {
    next_inode: u32,
    inodes: BTreeMap<u32, Inode>,
    live: BTreeMap<String, u32>,
    durable_names: BTreeMap<String, u32>,
}

impl DirectoryModel {
    fn write(&mut self, name: &str, bytes: &[u8]) {
        if let Some(&id) = self.live.get(name) {
            self.inodes.get_mut(&id).unwrap().live = bytes.to_vec();
            return;
        }
        let id = self.next_inode;
        self.next_inode += 1;
        self.inodes.insert(
            id,
            Inode {
                live: bytes.to_vec(),
                durable: None,
            },
        );
        self.live.insert(name.to_string(), id);
    }

    fn sync_file(&mut self, name: &str) {
        let id = self.live[name];
        let inode = self.inodes.get_mut(&id).unwrap();
        inode.durable = Some(inode.live.clone());
    }

    fn rename(&mut self, from: &str, to: &str) {
        let id = self.live.remove(from).expect("rename source");
        self.live.insert(to.to_string(), id);
    }

    fn sync_directory(&mut self) {
        self.durable_names = self.live.clone();
    }
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "blackbox-directory-{}-{}-{sequence}",
            std::process::id(),
            nonce.as_nanos()
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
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
