use crate::frame::IngestSample;
use crate::sync::SyncGate;
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{
    decode_sample, plan_repair, AppendIo, LockedWal, RepairIo, WalAppender, WalHeader,
    WAL_HEADER_LEN,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

struct SyncWal {
    inner: Mutex<LockedWal>,
    defer: AtomicBool,
    pending: Mutex<Vec<u8>>,
}

impl SyncWal {
    fn lock_inner(&self) -> std::sync::MutexGuard<'_, LockedWal> {
        self.inner.lock().expect("ingest wal")
    }

    fn flush_pending(&self) -> io::Result<()> {
        let mut pending = self.pending.lock().expect("ingest wal buffer");
        if pending.is_empty() {
            return Ok(());
        }
        let mut remaining = pending.as_slice();
        let mut inner = self.lock_inner();
        while !remaining.is_empty() {
            match inner.write_at_end(remaining) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero)),
                Ok(written) => remaining = &remaining[written..],
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        pending.clear();
        Ok(())
    }

    fn read_snapshot_shared(&self) -> io::Result<Vec<u8>> {
        self.flush_pending()?;
        self.lock_inner().read_snapshot()
    }

    fn truncate_shared(&self, len: u64) -> io::Result<()> {
        self.flush_pending()?;
        self.lock_inner().truncate(len)
    }

    fn sync_shared(&self) -> io::Result<()> {
        if self.defer.load(Ordering::SeqCst) {
            return Ok(());
        }
        self.flush_pending()?;
        self.lock_inner().sync()
    }

    fn durable_sync(&self) -> io::Result<()> {
        self.flush_pending()?;
        self.lock_inner().sync()
    }

    fn write_at_end_shared(&self, bytes: &[u8]) -> io::Result<usize> {
        if self.defer.load(Ordering::SeqCst) {
            self.pending
                .lock()
                .expect("ingest wal buffer")
                .extend_from_slice(bytes);
            return Ok(bytes.len());
        }
        self.flush_pending()?;
        self.lock_inner().write_at_end(bytes)
    }
}

impl RepairIo for SyncWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        self.read_snapshot_shared()
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.truncate_shared(len)
    }

    fn sync(&mut self) -> io::Result<()> {
        self.sync_shared()
    }

    fn repair_sync_required(&self) -> bool {
        self.lock_inner().repair_sync_required()
    }
}

impl AppendIo for SyncWal {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_at_end_shared(bytes)
    }
}

pub(crate) struct WalHandle<'a> {
    wal: &'a SyncWal,
}

impl RepairIo for WalHandle<'_> {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        self.wal.read_snapshot_shared()
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.wal.truncate_shared(len)
    }

    fn sync(&mut self) -> io::Result<()> {
        self.wal.sync_shared()
    }

    fn repair_sync_required(&self) -> bool {
        self.wal.repair_sync_required()
    }
}

impl AppendIo for WalHandle<'_> {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.wal.write_at_end_shared(bytes)
    }
}

/// Durable local ingest store backed by one WAL.
pub struct IngestStore {
    wal_file: SyncWal,
    accepted: Vec<IngestSample>,
    confirmed: u64,
    sync_failed: bool,
    engine: Engine,
    sync: SyncGate,
    buffered_wal: Option<WalAppender<'static, SyncWal>>,
}

impl IngestStore {
    pub fn open(dir: &Path) -> io::Result<Self> {
        Self::open_with_sync(dir, SyncGate::open())
    }

    pub fn open_with_sync(dir: &Path, sync: SyncGate) -> io::Result<Self> {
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
            inner: Mutex::new(LockedWal::lock(file)?),
            defer: AtomicBool::new(false),
            pending: Mutex::new(Vec::new()),
        };
        let recovered = plan_repair(&mut wal_file)
            .and_then(|plan| plan.apply())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        let accepted = decode_accepted(&recovered)?;
        let engine = Engine::new(Head::default());
        replay_accepted(&engine, &accepted)?;
        let confirmed = accepted.len() as u64;
        Ok(Self {
            wal_file,
            accepted,
            confirmed,
            sync_failed: false,
            engine,
            sync,
            buffered_wal: None,
        })
    }

    pub fn buffered_session_open(&self) -> bool {
        self.buffered_wal.is_some()
    }

    #[allow(unsafe_code)]
    pub fn begin_buffered_session(&mut self) -> io::Result<()> {
        if self.buffered_wal.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "buffered ingest session already open",
            ));
        }
        self.wal_file.defer.store(true, Ordering::SeqCst);
        let wal = WalAppender::open(&mut self.wal_file)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        // SAFETY: cleared in `end_buffered_session` before other `wal_file` access.
        self.buffered_wal = Some(unsafe { std::mem::transmute(wal) });
        Ok(())
    }

    pub fn end_buffered_session(&mut self) -> io::Result<()> {
        if self.buffered_wal.take().is_some() {
            self.wal_file.defer.store(false, Ordering::SeqCst);
        }
        Ok(())
    }

    pub fn append_buffered_session_chunks(
        &mut self,
        records: &[IngestSample],
        max_batch: usize,
    ) -> io::Result<()> {
        let wal = self.buffered_wal.as_mut().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "buffered ingest session is not open",
            )
        })?;
        let chunk = max_batch.max(1);
        for slice in records.chunks(chunk) {
            for record in slice {
                self.engine
                    .append(wal, record.series, record.sample)
                    .map_err(|error| {
                        io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                    })?;
            }
        }
        self.wal_file.flush_pending()?;
        self.accepted.extend(records.iter().copied());
        Ok(())
    }

    pub fn append(&mut self, record: IngestSample) -> io::Result<()> {
        self.append_buffered(record)?;
        self.barrier()
    }

    pub fn append_buffered(&mut self, record: IngestSample) -> io::Result<()> {
        if self.buffered_wal.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot append while buffered ingest session is open",
            ));
        }
        self.wal_file.defer.store(true, Ordering::SeqCst);
        let appended = (|| {
            let mut handle = WalHandle {
                wal: &self.wal_file,
            };
            let mut wal = WalAppender::open(&mut handle).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
            })?;
            self.engine
                .append(&mut wal, record.series, record.sample)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))
        })();
        self.wal_file.defer.store(false, Ordering::SeqCst);
        appended?;
        self.wal_file.flush_pending()?;
        self.accepted.push(record);
        Ok(())
    }

    pub fn append_buffered_batch(&mut self, records: &[IngestSample]) -> io::Result<()> {
        self.append_buffered_chunks(records, records.len().max(1))
    }

    /// Buffered append with one WAL session and bounded sub-batches (staged queue drain size).
    pub fn append_buffered_chunks(
        &mut self,
        records: &[IngestSample],
        max_batch: usize,
    ) -> io::Result<()> {
        if self.buffered_wal.is_some() {
            return self.append_buffered_session_chunks(records, max_batch);
        }
        let chunk = max_batch.max(1);
        self.wal_file.defer.store(true, Ordering::SeqCst);
        let appended: io::Result<()> = (|| {
            let mut handle = WalHandle {
                wal: &self.wal_file,
            };
            let mut wal = WalAppender::open(&mut handle).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
            })?;
            for slice in records.chunks(chunk) {
                for record in slice {
                    self.engine
                        .append(&mut wal, record.series, record.sample)
                        .map_err(|error| {
                            io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                        })?;
                }
            }
            Ok(())
        })();
        self.wal_file.defer.store(false, Ordering::SeqCst);
        appended?;
        self.wal_file.flush_pending()?;
        self.accepted.extend(records.iter().copied());
        Ok(())
    }

    pub fn barrier(&mut self) -> io::Result<()> {
        self.sync.wait_until_open();
        if self.sync.take_fail() {
            self.sync_failed = true;
            return Err(io::Error::other(format!(
                "ingest sync failed after confirmed sequence {}",
                self.confirmed
            )));
        }
        let synced = if self.buffered_wal.is_some() {
            self.wal_file.durable_sync()
        } else {
            self.wal_file.sync()
        };
        if let Err(error) = synced {
            self.sync_failed = true;
            return Err(error);
        }
        self.confirmed = self.accepted.len() as u64;
        Ok(())
    }

    pub fn sync_failed(&self) -> bool {
        self.sync_failed
    }

    pub fn accepted(&self) -> &[IngestSample] {
        &self.accepted
    }

    pub fn accepted_seq(&self) -> u64 {
        self.accepted.len() as u64
    }

    pub fn confirmed_seq(&self) -> u64 {
        self.confirmed
    }

    pub fn sync_gate(&self) -> SyncGate {
        self.sync.clone()
    }

    pub(crate) fn with_apply_session<R>(
        &mut self,
        body: impl FnOnce(&mut ApplySession<'_>) -> io::Result<R>,
    ) -> io::Result<R> {
        self.end_buffered_session()?;
        self.wal_file.defer.store(true, Ordering::SeqCst);
        let result = (|| {
            let wal_file = &self.wal_file;
            let mut handle = WalHandle { wal: wal_file };
            let mut wal = WalAppender::open(&mut handle).map_err(|error| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
            })?;
            let mut session = ApplySession {
                accepted: &mut self.accepted,
                confirmed: &mut self.confirmed,
                sync_failed: &mut self.sync_failed,
                engine: &self.engine,
                sync: &self.sync,
                wal_file,
                wal: &mut wal,
            };
            body(&mut session)
        })();
        self.wal_file.defer.store(false, Ordering::SeqCst);
        result
    }
}

pub(crate) struct ApplySession<'a> {
    accepted: &'a mut Vec<IngestSample>,
    confirmed: &'a mut u64,
    sync_failed: &'a mut bool,
    engine: &'a Engine,
    sync: &'a SyncGate,
    wal_file: &'a SyncWal,
    wal: &'a mut WalAppender<'a, WalHandle<'a>>,
}

impl ApplySession<'_> {
    pub(crate) fn append_chunks(
        &mut self,
        records: &[IngestSample],
        max_batch: usize,
    ) -> io::Result<()> {
        let chunk = max_batch.max(1);
        for slice in records.chunks(chunk) {
            for record in slice {
                self.engine
                    .append(self.wal, record.series, record.sample)
                    .map_err(|error| {
                        io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                    })?;
            }
        }
        self.wal_file.flush_pending()?;
        self.accepted.extend(records.iter().copied());
        Ok(())
    }

    pub(crate) fn barrier(&mut self) -> io::Result<()> {
        self.sync.wait_until_open();
        if self.sync.take_fail() {
            *self.sync_failed = true;
            return Err(io::Error::other(format!(
                "ingest sync failed after confirmed sequence {}",
                *self.confirmed
            )));
        }
        if let Err(error) = self.wal_file.durable_sync() {
            *self.sync_failed = true;
            return Err(error);
        }
        *self.confirmed = self.accepted.len() as u64;
        Ok(())
    }

    pub(crate) fn accepted(&self) -> &[IngestSample] {
        self.accepted
    }

    pub(crate) fn accepted_seq(&self) -> u64 {
        self.accepted.len() as u64
    }

    pub(crate) fn confirmed_seq(&self) -> u64 {
        *self.confirmed
    }

    pub(crate) fn sync_failed(&self) -> bool {
        *self.sync_failed
    }

    pub(crate) fn sync_gate(&self) -> SyncGate {
        self.sync.clone()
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
