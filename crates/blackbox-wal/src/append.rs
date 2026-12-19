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
