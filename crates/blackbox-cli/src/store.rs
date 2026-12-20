use crate::frame::IngestSample;
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{
    decode_sample, plan_repair, AppendIo, LockedWal, RepairIo, WalAppender, WalHeader, WAL_HEADER_LEN,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::Path,
};

struct SyncWal {
    inner: LockedWal,
}

impl RepairIo for SyncWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        self.inner.read_snapshot()
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.inner.truncate(len)
    }

    fn sync(&mut self) -> io::Result<()> {
        self.inner.sync()
    }

    fn repair_sync_required(&self) -> bool {
        self.inner.repair_sync_required()
    }
}

impl AppendIo for SyncWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.inner.write_at_end(bytes)
    }
}

/// Durable local ingest store backed by one WAL.
pub struct IngestStore {
    wal_file: SyncWal,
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
        let mut wal_file = SyncWal {
            inner: LockedWal::lock(file)?,
        };
        let recovered = plan_repair(&mut wal_file)
            .and_then(|plan| plan.apply())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        let accepted = decode_accepted(&recovered)?;
        let engine = Engine::new(Head::default());
        replay_accepted(&engine, &accepted)?;
        Ok(Self {
            wal_file,
            accepted,
            engine,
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

    pub fn accepted(&self) -> &[IngestSample] {
        &self.accepted
    }
}

struct ReplayWal(Vec<u8>);

impl blackbox_wal::RepairIo for ReplayWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl blackbox_wal::AppendIo for ReplayWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

fn replay_accepted(engine: &Engine, accepted: &[IngestSample]) -> io::Result<()> {
    let mut wal = ReplayWal(
        WalHeader {
            flags: 0,
            created_ns: 0,
        }
        .encode()
        .to_vec(),
    );
    let mut appender = WalAppender::open(&mut wal)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
    for record in accepted {
        engine
            .append(&mut appender, record.series, record.sample)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
    }
    Ok(())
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
