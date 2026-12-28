use std::{collections::HashMap, io};

use crate::{
    decode_record, decode_sample, encode_sample, MarkKind, Sample, SealMark, SeriesId,
    StorageError, WalHeader, WalRecord, WAL_HEADER_LEN,
};

/// A failure to open or append to a sample WAL.
#[derive(Debug, PartialEq, Eq)]
pub enum AppendError {
    Io(io::ErrorKind),
    Storage(StorageError),
    Poisoned,
}

/// A failure to append a batch of samples.
#[derive(Debug, PartialEq, Eq)]
pub enum BatchError {
    /// The sample at zero-based `index` is invalid and nothing was written.
    Rejected { index: usize, error: StorageError },
    /// The session or the backend failed.
    Append(AppendError),
}

// Sample records that no committed seal covers, and how many of them the
// last begin mark saw. `last` is a committed mark that no other mark followed
// and how many records it covered.
#[derive(Default)]
struct Coverage {
    unsealed: usize,
    cut: usize,
    last: Option<(SealMark, usize)>,
}

impl Coverage {
    fn mark(&mut self, mark: &SealMark) {
        let last = self.last.take();
        match mark.kind() {
            MarkKind::Begin => self.cut = self.unsealed,
            MarkKind::Committed => {
                let covered = self.cut.min(self.unsealed);
                self.unsealed -= covered;
                self.last = Some((mark.clone(), covered));
                self.cut = 0;
            }
            // Directly after its committed mark, this takes the commit back.
            MarkKind::Aborted => {
                let taken_back = last.filter(|(commit, _)| commit.aborted() == *mark);
                self.unsealed += taken_back.map_or(0, |(_, covered)| covered);
                self.cut = 0;
            }
        }
    }
}

type Scan = (i64, HashMap<SeriesId, i64>, Coverage);

// Rebuild ordering state and coverage from checked, complete records.
fn scan_timestamps(bytes: &[u8]) -> Result<Scan, AppendError> {
    let header = WalHeader::decode(bytes).map_err(AppendError::Storage)?;
    let mut timestamps = HashMap::new();
    let mut coverage = Coverage::default();
    let mut offset = WAL_HEADER_LEN;
    while offset < bytes.len() {
        let (record, consumed) =
            decode_record(&bytes[offset..], offset as u64).map_err(AppendError::Storage)?;
        match record {
            WalRecord::Sample(series, sample) => {
                check_timestamp(&timestamps, series, sample.t_ns).map_err(AppendError::Storage)?;
                timestamps.insert(series, sample.t_ns);
                coverage.unsealed += 1;
            }
            WalRecord::Mark(mark) => coverage.mark(&mark),
        }
        offset += consumed;
    }
    Ok((header.created_ns, timestamps, coverage))
}

fn check_timestamp(
    timestamps: &HashMap<SeriesId, i64>,
    series: SeriesId,
    got_ns: i64,
) -> Result<(), StorageError> {
    if let Some(&prev_ns) = timestamps.get(&series).filter(|&&prev_ns| got_ns < prev_ns) {
        return Err(StorageError::OutOfOrderTimestamp {
            series,
            prev_ns,
            got_ns,
        });
    }
    Ok(())
}

/// An exclusive append session for an existing sample WAL.
pub struct WalAppender<'a, B: ?Sized> {
    backend: &'a mut B,
    created_ns: i64,
    timestamps: HashMap<SeriesId, i64>,
    coverage: Coverage,
    durable_end: usize,
    written_end: usize,
    synced: bool,
    poisoned: bool,
}

impl<'a, B: crate::AppendIo + ?Sized> WalAppender<'a, B> {
    /// Opens a WAL with a valid header, complete records and ordered samples.
    ///
    /// Recover a damaged tail with the repair API before opening a session.
    pub fn open(backend: &'a mut B) -> Result<Self, AppendError> {
        let bytes = backend
            .read_snapshot()
            .map_err(|error| AppendError::Io(error.kind()))?;
        let (created_ns, timestamps, coverage) = scan_timestamps(&bytes)?;
        Ok(Self {
            backend,
            created_ns,
            timestamps,
            coverage,
            durable_end: bytes.len(),
            written_end: bytes.len(),
            synced: false,
            poisoned: false,
        })
    }

    /// Appends one sample and returns success only after syncing it.
    ///
    /// Timestamps may repeat within a series. Repeated samples are stored as
    /// separate records. A write or sync error poisons this session. A failed
    /// append may still be present on reopen if its complete frame survived.
    pub fn append(&mut self, series: SeriesId, sample: Sample) -> Result<(), AppendError> {
        let bytes = self.prepare_sample(&[], series, sample)?;
        self.persist(&bytes)?;
        self.timestamps.insert(series, sample.t_ns);
        self.coverage.unsealed += 1;
        Ok(())
    }

    /// Appends one seal mark and returns success only after syncing it.
    ///
    /// Failures poison the session as in [`Self::append`].
    pub fn append_mark(&mut self, mark: &SealMark) -> Result<(), AppendError> {
        let end = self.batch_end(&[])?;
        let bytes = mark.encode(end as u64).map_err(AppendError::Storage)?;
        self.persist(&bytes)?;
        self.coverage.mark(mark);
        Ok(())
    }

    /// Appends samples in input order and syncs them once.
    ///
    /// The whole batch is checked first: a rejected batch writes nothing and leaves
    /// the session usable. Write and sync failures behave as in [`Self::append`],
    /// so complete leading records may survive. An empty batch performs no I/O.
    pub fn append_batch(&mut self, samples: &[(SeriesId, Sample)]) -> Result<(), BatchError> {
        let mut end = self.batch_end(&[]).map_err(BatchError::Append)?;
        let mut latest = HashMap::new();
        let mut bytes = Vec::new();
        for (index, &(series, sample)) in samples.iter().enumerate() {
            if let Some(&t_ns) = self.timestamps.get(&series) {
                latest.entry(series).or_insert(t_ns);
            }
            check_timestamp(&latest, series, sample.t_ns)
                .map_err(|error| BatchError::Rejected { index, error })?;
            latest.insert(series, sample.t_ns);
            let frame = encode_sample(series, sample, end as u64)
                .map_err(|error| BatchError::Rejected { index, error })?;
            end = Self::checked_end(end, frame.len()).map_err(BatchError::Append)?;
            bytes.extend_from_slice(&frame);
        }
        if !bytes.is_empty() {
            self.persist(&bytes).map_err(BatchError::Append)?;
            self.timestamps.extend(latest);
            self.coverage.unsealed += samples.len();
        }
        Ok(())
    }

    pub(crate) fn stage(
        &mut self,
        batch: &mut Vec<u8>,
        series: SeriesId,
        sample: Sample,
    ) -> Result<(), AppendError> {
        let bytes = self.prepare_sample(batch, series, sample)?;
        batch.extend_from_slice(&bytes);
        self.timestamps.insert(series, sample.t_ns);
        self.coverage.unsealed += 1;
        Ok(())
    }

    fn prepare_sample(
        &self,
        batch: &[u8],
        series: SeriesId,
        sample: Sample,
    ) -> Result<Vec<u8>, AppendError> {
        let end = self.batch_end(batch)?;
        check_timestamp(&self.timestamps, series, sample.t_ns).map_err(AppendError::Storage)?;
        let bytes = encode_sample(series, sample, end as u64).map_err(AppendError::Storage)?;
        Self::checked_end(end, bytes.len())?;
        Ok(bytes)
    }

    /// Returns the number of sample records that no committed seal mark covers.
    pub fn unsealed_records(&self) -> usize {
        self.coverage.unsealed
    }

    /// Returns how many records `commit` covered if it is the last seal mark
    /// of the log, so that its aborted form would take the commit back.
    pub fn records_taken_back(&self, commit: &SealMark) -> Option<usize> {
        let last = self.coverage.last.as_ref();
        last.filter(|(mark, _)| mark == commit)
            .map(|&(_, covered)| covered)
    }

    /// Returns the creation time that the header held when the session opened.
    pub fn created_ns(&self) -> i64 {
        self.created_ns
    }

    /// Returns the end of the last complete written frame or the verified opening length.
    pub fn written_end(&self) -> usize {
        self.written_end
    }

    /// Returns the end of the last successful sync in this session.
    ///
    /// Opening validates readable bytes without confirming durability.
    pub fn confirmed_durable_end(&self) -> Option<usize> {
        self.synced.then_some(self.durable_end)
    }

    pub(crate) fn durable_end(&self) -> usize {
        self.durable_end
    }

    fn batch_end(&self, batch: &[u8]) -> Result<usize, AppendError> {
        if self.poisoned {
            return Err(AppendError::Poisoned);
        }
        Self::checked_end(self.durable_end, batch.len())
    }

    fn checked_end(end: usize, len: usize) -> Result<usize, AppendError> {
        end.checked_add(len)
            .ok_or(AppendError::Storage(StorageError::BoundsViolation {
                offset: end as u64,
                len,
            }))
    }

    pub(crate) fn persist(&mut self, bytes: &[u8]) -> Result<(), AppendError> {
        let next_end = self.batch_end(bytes)?;
        self.poisoned = true;
        let mut remaining = bytes;
        if let Err(error) = self.write_batch(&mut remaining) {
            let mut written = &bytes[..bytes.len() - remaining.len()];
            while let Ok((_, _, consumed)) = decode_sample(written, self.written_end as u64) {
                self.written_end += consumed;
                written = &written[consumed..];
            }
            return Err(error);
        }
        self.written_end = next_end;
        self.backend
            .sync()
            .map_err(|error| AppendError::Io(error.kind()))?;
        self.durable_end = next_end;
        self.synced = true;
        self.poisoned = false;
        Ok(())
    }

    fn write_batch(&mut self, remaining: &mut &[u8]) -> Result<(), AppendError> {
        while !remaining.is_empty() {
            match self.backend.write_at_end(remaining) {
                Ok(0) => return Err(AppendError::Io(io::ErrorKind::WriteZero)),
                Ok(written) => {
                    *remaining = remaining
                        .get(written..)
                        .ok_or(AppendError::Io(io::ErrorKind::InvalidData))?;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(AppendError::Io(error.kind())),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppendIo, RepairIo};
    struct ShortBatch;

    impl RepairIo for ShortBatch {
        fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
            Ok(b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0".to_vec())
        }

        fn truncate(&mut self, _: u64) -> io::Result<()> {
            unreachable!()
        }

        fn sync(&mut self) -> io::Result<()> {
            panic!("failed batch must not sync")
        }
    }

    impl AppendIo for ShortBatch {
        fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
            match bytes.len() {
                52 => Ok(33),
                19 => Err(io::ErrorKind::BrokenPipe.into()),
                len => panic!("unexpected write length {len}"),
            }
        }
    }

    #[test]
    fn failed_batch_counts_only_complete_frames_before_the_write_error() {
        let mut backend = ShortBatch;
        let mut wal = WalAppender::open(&mut backend).unwrap();
        let mut batch = Vec::new();
        let sample = Sample {
            t_ns: 1,
            value: 2.0,
        };
        wal.stage(&mut batch, SeriesId(3), sample).unwrap();
        wal.stage(&mut batch, SeriesId(3), sample).unwrap();
        assert_eq!(
            wal.persist(&batch),
            Err(AppendError::Io(io::ErrorKind::BrokenPipe))
        );
        assert_eq!(wal.written_end(), 42);
        assert_eq!(wal.confirmed_durable_end(), None);
        assert_eq!(wal.persist(&batch), Err(AppendError::Poisoned));
    }
}
