use crate::frame::IngestSample;
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{decode_sample, plan_repair, LockedWal, WalAppender, WalHeader, WAL_HEADER_LEN};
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
    accepted: Vec<IngestSample>,
    engine: Engine,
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
        let accepted = decode_accepted(&recovered)?;
        Ok(Self {
            path,
            wal_file,
            recovered,
            accepted,
            engine: Engine::new(Head::default()),
        })
    }

    pub fn append(&mut self, record: IngestSample) -> io::Result<()> {
        let mut wal = WalAppender::open(&mut self.wal_file)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        self.engine
            .append(&mut wal, record.series, record.sample)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        self.accepted.push(record);
        Ok(())
    }

    pub fn recovered(&self) -> &[u8] {
        &self.recovered
    }

    pub fn accepted(&self) -> &[IngestSample] {
        &self.accepted
    }
}

fn decode_accepted(bytes: &[u8]) -> io::Result<Vec<IngestSample>> {
    let mut accepted = Vec::new();
    let mut offset = WAL_HEADER_LEN;
    while offset < bytes.len() {
        let (series, sample, consumed) = decode_sample(&bytes[offset..], offset as u64)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        accepted.push(IngestSample { series, sample });
        offset += consumed;
    }
    Ok(accepted)
}
