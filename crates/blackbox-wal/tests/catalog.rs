use std::{
    fs::{self, OpenOptions},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use blackbox_wal::{ChannelKey, LockedWal, SeriesCatalog, SeriesId};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("blackbox-catalog-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("cannot create catalog fixture: {error}"),
            }
        }
    }
    fn lock(&self) -> LockedWal {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.0.join("catalog"))
            .unwrap();
        LockedWal::lock(file).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
