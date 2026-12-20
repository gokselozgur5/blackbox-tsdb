use blackbox_wal::{plan_repair, LockedWal, WalHeader};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Durable local ingest store backed by one WAL.
pub struct IngestStore {
    path: PathBuf,
    wal_file: LockedWal,
    recovered: Vec<u8>,
}

impl IngestStore {
    pub fn open(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join("ingest.wal");
        if !path.exists() {
            let mut file = File::create(&path)?;
            file.write_all(
                &WalHeader {
                    flags: 0,
                    created_ns: 0,
                }
                .encode(),
            )?;
            file.sync_all()?;
        }
        let file = OpenOptions::new().read(true).append(true).open(&path)?;
        let mut wal_file = LockedWal::lock(file)?;
        let recovered = plan_repair(&mut wal_file)
            .and_then(|plan| plan.apply())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        Ok(Self {
            path,
            wal_file,
            recovered,
        })
    }

    pub fn recovered(&self) -> &[u8] {
        &self.recovered
    }
}
