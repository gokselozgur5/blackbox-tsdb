#![cfg(unix)]
use blackbox_engine::seal::{seal, FileSeal};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf};

const IMAGE: &[u8] = b"\
    \x42\x53\x45\x47\x01\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\
    \x1d\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x1d\x57\xda\xe6\
    \xa1\x12\x5b\xea\x03\x00\x00\x00\x01\x00\x00\x00\xa0\x00\x00\x00\
    \x40\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x1d\x3f\xf4\x00\x00\
    \x00\x00\x00\x00\x03\x00\x00\x00\x01\x00\x00\x00\x1d\x00\x00\x00\
    \x00\x00\x00\x00\x1d\x00\x00\x00\x00\x00\x00\x00\x20\x00\x00\x00\
    \x24\x00\x00\x00\x44\x00\x00\x00\x00\x00\x00\x00\xc5\xb2\x83\x79\
    \x47\x45\x53\x42";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "blackbox-restart-{}-{}-{sequence}",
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
fn identical_publication_removes_only_its_reserved_staging_file() {
    let fixture = Fixture::new();
    let destination = fixture.0.join("current.seg");
    let orphan = destination.with_extension("seg.tmp");
    seal(&mut FileSeal::new(destination.clone()), IMAGE, || ()).unwrap();
    fs::write(&orphan, &IMAGE[..5]).unwrap();
    seal(&mut FileSeal::new(destination.clone()), IMAGE, || ()).unwrap();
    assert_eq!(fs::read(destination).unwrap(), IMAGE);
    assert!(!orphan.exists());
}
