use blackbox_engine::engine::Engine;
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender, WalHeader};
use std::{error::Error, fs, io::Write, path::PathBuf, time::SystemTime};

pub struct Fixture(PathBuf);

impl Fixture {
    pub fn create() -> Result<Self, Box<dyn Error>> {
        let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        let path = std::env::temp_dir().join(format!(
            "blackbox-replay-{}-{}",
            std::process::id(),
            nonce.as_nanos()
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    pub fn ingest(
        &self,
        engine: &Engine,
        generation: i64,
        input: &[(SeriesId, Sample)],
    ) -> Result<(), Box<dyn Error>> {
        let path = self.0.join(format!("{generation}.wal"));
        let mut file = fs::File::options()
            .read(true)
            .append(true)
            .create_new(true)
            .open(path)?;
        let header = WalHeader {
            flags: 0,
            created_ns: generation,
        };
        file.write_all(&header.encode())?;
        let mut backend = LockedWal::lock(file)?;
        let mut wal = WalAppender::open(&mut backend).expect("open initialized WAL");
        for &(series, sample) in input {
            engine.append(&mut wal, series, sample)?;
        }
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
