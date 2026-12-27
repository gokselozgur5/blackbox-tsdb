use crate::frame::IngestSample;
use crate::sync::SyncGate;
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{
    decode_record, plan_repair, AppendError, AppendIo, LockedWal, RepairError, RepairIo,
    WalAppender, WalHeader, WalRecord, WAL_HEADER_LEN,
};
use std::{
    fs::{self, OpenOptions, TryLockError},
    io,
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
        let mut inner = self.lock_inner();
        write_pending(&mut pending, |bytes| inner.write_at_end(bytes))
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

/// Writes `pending` in order and removes each byte once it is written, so a retry
/// after an error continues where the last write stopped.
fn write_pending(
    pending: &mut Vec<u8>,
    mut write: impl FnMut(&[u8]) -> io::Result<usize>,
) -> io::Result<()> {
    let mut done = 0;
    let result = loop {
        if done == pending.len() {
            break Ok(());
        }
        match write(&pending[done..]) {
            Ok(0) => break Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => done += written,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => break Err(error),
        }
    };
    pending.drain(..done);
    result
}

/// Writes the header of a log that has no bytes yet.
///
/// The caller holds the file lock, so only one opener writes it.
fn write_missing_header(wal: &mut LockedWal) -> io::Result<()> {
    if !wal.is_empty()? {
        return Ok(());
    }
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    let mut pending = header.encode().to_vec();
    write_pending(&mut pending, |bytes| wal.write_at_end(bytes))?;
    wal.sync()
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
    /// Appended samples whose bytes may not have reached the log yet.
    unflushed: Vec<IngestSample>,
    confirmed: u64,
    sync_failed: bool,
    engine: Engine,
    sync: SyncGate,
}

impl IngestStore {
    /// Opens or creates the store in `dir`.
    ///
    /// Returns `WouldBlock` while another store has the log open. This can last
    /// a moment after a drop while the process starts a child.
    pub fn open(dir: &Path) -> io::Result<Self> {
        Self::open_with_sync(dir, SyncGate::open())
    }

    pub fn open_with_sync(dir: &Path, sync: SyncGate) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join("ingest.wal");
        let file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(&path)?;
        let mut locked = LockedWal::try_lock(file).map_err(lock_error)?;
        write_missing_header(&mut locked)?;
        let mut wal_file = SyncWal {
            inner: Mutex::new(locked),
            defer: AtomicBool::new(false),
            pending: Mutex::new(Vec::new()),
        };
        // Refuse a marked log before repair, so a refused open leaves the file as it was.
        let plan = plan_repair(&mut wal_file).map_err(repair_error)?;
        let accepted = decode_accepted(plan.verified_prefix())?;
        plan.apply().map_err(repair_error)?;
        let engine = Engine::new(Head::default());
        replay_accepted(&engine, &accepted)?;
        let confirmed = accepted.len() as u64;
        Ok(Self {
            wal_file,
            accepted,
            unflushed: Vec::new(),
            confirmed,
            sync_failed: false,
            engine,
            sync,
        })
    }

    pub fn append(&mut self, record: IngestSample) -> io::Result<()> {
        self.append_buffered(record)?;
        self.barrier()
    }

    pub fn append_buffered(&mut self, record: IngestSample) -> io::Result<()> {
        self.wal_file.defer.store(true, Ordering::SeqCst);
        let appended = (|| {
            let mut handle = WalHandle {
                wal: &self.wal_file,
            };
            let mut wal = WalAppender::open(&mut handle).map_err(append_error)?;
            self.engine
                .append(&mut wal, record.series, record.sample)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))
        })();
        self.wal_file.defer.store(false, Ordering::SeqCst);
        appended?;
        self.unflushed.push(record);
        self.wal_file.flush_pending()?;
        self.accepted.append(&mut self.unflushed);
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
        let chunk = max_batch.max(1);
        self.wal_file.defer.store(true, Ordering::SeqCst);
        let appended: io::Result<()> = (|| {
            let mut handle = WalHandle {
                wal: &self.wal_file,
            };
            let mut wal = WalAppender::open(&mut handle).map_err(append_error)?;
            for slice in records.chunks(chunk) {
                for record in slice {
                    self.engine
                        .append(&mut wal, record.series, record.sample)
                        .map_err(|error| {
                            io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
                        })?;
                    self.unflushed.push(*record);
                }
            }
            Ok(())
        })();
        self.wal_file.defer.store(false, Ordering::SeqCst);
        appended?;
        self.wal_file.flush_pending()?;
        self.accepted.append(&mut self.unflushed);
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
        if let Err(error) = self.wal_file.sync() {
            self.sync_failed = true;
            return Err(error);
        }
        self.accepted.append(&mut self.unflushed);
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

    /// Runs `body` with log writes buffered, then writes the buffer to the log
    /// file unless a sync has failed, even when `body` returned an error.
    /// The write is not a sync and does not move `confirmed_seq`.
    pub(crate) fn with_apply_session<R>(
        &mut self,
        body: impl FnOnce(&mut ApplySession<'_>) -> io::Result<R>,
    ) -> io::Result<R> {
        self.wal_file.defer.store(true, Ordering::SeqCst);
        let result = (|| {
            let wal_file = &self.wal_file;
            let mut handle = WalHandle { wal: wal_file };
            let mut wal = WalAppender::open(&mut handle).map_err(append_error)?;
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
        // The state of the file is not known after a failed sync.
        if !self.sync_failed {
            let written = self.wal_file.flush_pending();
            // The error of the body comes before the error of the write.
            return result.and_then(|value| written.map(|()| value));
        }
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
                self.accepted.push(*record);
            }
        }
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

fn marked_log(offset: usize) -> io::Error {
    let message = format!("ingest store cannot open a log with a seal mark at offset {offset}");
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn lock_error(error: TryLockError) -> io::Error {
    match error {
        TryLockError::WouldBlock => io::Error::new(
            io::ErrorKind::WouldBlock,
            "another process or store has the ingest log open",
        ),
        TryLockError::Error(error) => error,
    }
}

fn repair_error(error: RepairError) -> io::Error {
    let kind = match error {
        RepairError::Io(kind) => kind,
        _ => io::ErrorKind::InvalidData,
    };
    io::Error::new(kind, format!("{error:?}"))
}

fn append_error(error: AppendError) -> io::Error {
    let kind = match error {
        AppendError::Io(kind) => kind,
        _ => io::ErrorKind::InvalidData,
    };
    io::Error::new(kind, format!("{error:?}"))
}

fn decode_accepted(bytes: &[u8]) -> io::Result<Vec<IngestSample>> {
    let mut accepted = Vec::new();
    let mut offset = WAL_HEADER_LEN;
    while offset < bytes.len() {
        let (record, consumed) = decode_record(&bytes[offset..], offset as u64)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        match record {
            WalRecord::Sample(series, sample) => accepted.push(IngestSample { series, sample }),
            // A seal may have moved earlier samples into a segment, so none are re-accepted.
            WalRecord::Mark(_) => return Err(marked_log(offset)),
        }
        offset += consumed;
    }
    Ok(accepted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use blackbox_wal::{Sample, SeriesId};

    fn at(t_ns: i64) -> IngestSample {
        IngestSample {
            series: SeriesId(1),
            sample: Sample { t_ns, value: 0.0 },
        }
    }

    #[test]
    fn repair_io_errors_keep_their_kind() {
        let denied = RepairError::Io(io::ErrorKind::PermissionDenied);
        assert_eq!(repair_error(denied).kind(), io::ErrorKind::PermissionDenied);
        let stale = repair_error(RepairError::StalePlan);
        assert_eq!(stale.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_failed_flush_keeps_only_the_unwritten_bytes() {
        let (mut calls, mut received) = (0, Vec::new());
        let mut write = |bytes: &[u8]| {
            calls += 1;
            if calls == 2 {
                return Err(io::Error::from(io::ErrorKind::StorageFull));
            }
            let taken = bytes.len().min(4);
            received.extend_from_slice(&bytes[..taken]);
            Ok(taken)
        };
        let mut pending = b"abcdef".to_vec();
        let error = write_pending(&mut pending, &mut write).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(pending, b"ef");
        write_pending(&mut pending, &mut write).unwrap();
        assert!(pending.is_empty());
        assert_eq!(received, b"abcdef");
    }

    #[test]
    fn append_io_errors_keep_their_kind() {
        let full = AppendError::Io(io::ErrorKind::StorageFull);
        assert_eq!(append_error(full).kind(), io::ErrorKind::StorageFull);
        let poisoned = append_error(AppendError::Poisoned);
        assert_eq!(poisoned.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_refused_record_keeps_the_session_equal_to_the_log() {
        let name = format!("blackbox-session-refused-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        let times = |store: &IngestStore| {
            let accepted = store.accepted().iter();
            accepted.map(|r| r.sample.t_ns).collect::<Vec<_>>()
        };
        let mut store = IngestStore::open(&dir).unwrap();
        store.append_buffered_chunks(&[at(1)], 1).unwrap();
        store.barrier().unwrap();
        let (refused, after_call, after_barrier) = store
            .with_apply_session(|session| {
                let refused = session.append_chunks(&[at(3), at(2)], 2);
                let after_call = session.accepted_seq();
                session.barrier()?;
                Ok((refused, after_call, session.confirmed_seq()))
            })
            .unwrap();
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(after_call, 2);
        assert_eq!(after_barrier, 2);
        assert_eq!(times(&store), [1, 3]);
        drop(store);
        let reopened = IngestStore::open(&dir).unwrap();
        assert_eq!(times(&reopened), [1, 3]);
        drop(reopened);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_session_that_ends_without_a_barrier_keeps_its_records() {
        let name = format!("blackbox-session-unbarred-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        let times = |store: &IngestStore| {
            let accepted = store.accepted().iter();
            accepted.map(|r| r.sample.t_ns).collect::<Vec<_>>()
        };
        let mut store = IngestStore::open(&dir).unwrap();
        let refused = store.with_apply_session(|session| session.append_chunks(&[at(3), at(2)], 2));
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(times(&store), [3]);
        drop(store);
        let reopened = IngestStore::open(&dir).unwrap();
        assert_eq!(times(&reopened), [3]);
        drop(reopened);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_session_writes_nothing_after_a_failed_sync() {
        let name = format!("blackbox-session-failed-sync-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        let gate = SyncGate::open();
        let mut store = IngestStore::open_with_sync(&dir, gate.clone()).unwrap();
        let log = dir.join("ingest.wal");
        let len = fs::metadata(&log).unwrap().len();
        gate.fail_next();
        let failed = store.with_apply_session(|session| {
            session.append_chunks(&[at(1)], 1)?;
            session.barrier()
        });
        failed.unwrap_err();
        assert!(store.sync_failed());
        assert_eq!(fs::metadata(&log).unwrap().len(), len);
        drop(store);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_session_reports_a_failed_write_after_the_error_of_its_body() {
        let name = format!("blackbox-session-failed-write-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&dir);
        let read_only_store = || {
            let mut store = IngestStore::open(&dir).unwrap();
            let copy = dir.join("read-only.wal");
            fs::copy(dir.join("ingest.wal"), &copy).unwrap();
            let file = OpenOptions::new().read(true).open(&copy).unwrap();
            store.wal_file.inner = Mutex::new(LockedWal::try_lock(file).unwrap());
            store
        };
        let written =
            read_only_store().with_apply_session(|session| session.append_chunks(&[at(1)], 1));
        assert!(written.is_err());
        let refused: io::Result<()> = read_only_store().with_apply_session(|session| {
            session.append_chunks(&[at(1)], 1)?;
            Err(io::ErrorKind::BrokenPipe.into())
        });
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        fs::remove_dir_all(&dir).unwrap();
    }
}
