use std::{collections::HashMap, io};

use crate::{decode_sample, SeriesId, StorageError, WalHeader, WAL_HEADER_LEN};

/// A failure to open or append to a sample WAL.
#[derive(Debug, PartialEq, Eq)]
pub enum AppendError {
    Io(io::ErrorKind),
    Storage(StorageError),
    Poisoned,
}

// Rebuild ordering state only from checked, complete sample records.
fn scan_timestamps(bytes: &[u8]) -> Result<HashMap<SeriesId, i64>, AppendError> {
    WalHeader::decode(bytes).map_err(AppendError::Storage)?;
    let mut timestamps = HashMap::new();
    let mut offset = WAL_HEADER_LEN;
    while offset < bytes.len() {
        let (series, sample, consumed) =
            decode_sample(&bytes[offset..], offset as u64).map_err(AppendError::Storage)?;
        check_timestamp(&timestamps, series, sample.t_ns)?;
        timestamps.insert(series, sample.t_ns);
        offset += consumed;
    }
    Ok(timestamps)
}

fn check_timestamp(
    timestamps: &HashMap<SeriesId, i64>,
    series: SeriesId,
    got_ns: i64,
) -> Result<(), AppendError> {
    if let Some(&prev_ns) = timestamps.get(&series).filter(|&&prev_ns| got_ns < prev_ns) {
        return Err(AppendError::Storage(StorageError::OutOfOrderTimestamp {
            series,
            prev_ns,
            got_ns,
        }));
    }
    Ok(())
}

/// An exclusive append session for an existing sample WAL.
pub struct WalAppender<'a, B: ?Sized> {
    backend: &'a mut B,
    timestamps: HashMap<SeriesId, i64>,
    end: Option<usize>,
}

impl<'a, B: crate::AppendIo + ?Sized> WalAppender<'a, B> {
    /// Opens a WAL with a valid header and complete, ordered sample records.
    ///
    /// Recover a damaged tail with the repair API before opening a session.
    pub fn open(backend: &'a mut B) -> Result<Self, AppendError> {
        let bytes = backend
            .read_snapshot()
            .map_err(|error| AppendError::Io(error.kind()))?;
        Ok(Self {
            backend,
            timestamps: scan_timestamps(&bytes)?,
            end: Some(bytes.len()),
        })
    }
}
