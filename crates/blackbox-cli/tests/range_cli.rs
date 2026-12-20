use blackbox_wal::{encode_sample, Sample, SeriesId, WalHeader};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Fixture(PathBuf);

impl Fixture {
    fn create() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "blackbox-range-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_wal(path: &Path, samples: &[(SeriesId, Sample)]) {
    let mut bytes = WalHeader {
        flags: 0,
        created_ns: 0,
    }
    .encode()
    .to_vec();
    for &(series, sample) in samples {
        bytes.extend(encode_sample(series, sample, bytes.len() as u64).unwrap());
    }
    fs::write(path, bytes).unwrap();
}
