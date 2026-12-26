//! Reading a sample log that carries seal marks.

use crate::{
    head::RestoreError,
    seal::{seal, FileSeal, SealError},
};
use blackbox_wal::{
    decode_record, AppendError, AppendIo, MarkKind, Sample, SealMark, SeriesId, WalAppender,
    WalRecord, WAL_HEADER_LEN,
};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

/// The seal marks of a log do not allow it to be restored.
#[derive(Debug, PartialEq, Eq)]
pub enum CheckpointError {
    /// The mark at `offset` does not close an open seal of the same image.
    UnmatchedMark { offset: u64 },
    /// The seal begun at `offset` is unresolved; only recovery can decide it.
    OpenSeal { offset: u64 },
    /// The file of an open seal could not be published again.
    Publish(std::io::ErrorKind),
    /// The resolution of an open seal could not be made durable.
    Mark(AppendError),
}

impl From<SealError> for CheckpointError {
    fn from(error: SealError) -> Self {
        Self::Publish(match error {
            SealError::Inspect(error)
            | SealError::Write(error)
            | SealError::FileSync(error)
            | SealError::Rename(error)
            | SealError::DirectorySync(error) => error.kind(),
            SealError::Collision => std::io::ErrorKind::AlreadyExists,
            SealError::InvalidImage(_) => std::io::ErrorKind::InvalidData,
        })
    }
}

/// The samples of a log that no committed seal covers.
pub(crate) struct Log {
    pub(crate) unsealed: Vec<(SeriesId, Sample)>,
    /// An unresolved begin mark, the samples before it and its offset.
    pub(crate) open: Option<(SealMark, usize, u64)>,
}

impl Log {
    /// Drops the samples of an open seal whose file is supplied and returns it.
    pub(crate) fn complete(
        &mut self,
        paths: &[PathBuf],
        images: &[Vec<u8>],
    ) -> Option<(SealMark, usize)> {
        let (mark, cut, _) = self.open.take()?;
        let name = Some(OsStr::new(mark.name()));
        let index = (0..paths.len())
            .find(|&i| paths[i].file_name() == name && mark.names_image(&images[i]))?;
        self.unsealed.drain(..cut);
        Some((mark, index))
    }
}

pub(crate) fn commit<B: AppendIo + ?Sized>(
    wal: &mut B,
    mark: &SealMark,
    path: &Path,
    image: &[u8],
) -> Result<(), CheckpointError> {
    let mut appender = WalAppender::open(wal).map_err(CheckpointError::Mark)?;
    seal(&mut FileSeal::new(path.to_path_buf()), image, || ())?;
    appender
        .append_mark(&mark.committed())
        .map_err(CheckpointError::Mark)
}

/// Reads the records of a log whose header has been checked.
pub(crate) fn scan(wal: &[u8]) -> Result<Log, RestoreError> {
    let mut unsealed = Vec::new();
    // The last unresolved begin mark, the samples before it and its offset.
    let mut open = None;
    let mut offset = WAL_HEADER_LEN;
    while offset < wal.len() {
        let (record, consumed) =
            decode_record(&wal[offset..], offset as u64).map_err(RestoreError::Wal)?;
        match record {
            WalRecord::Sample(series, sample) => unsealed.push((series, sample)),
            WalRecord::Mark(mark) if mark.kind() == MarkKind::Begin => {
                open = Some((mark, unsealed.len(), offset as u64));
            }
            WalRecord::Mark(mark) => {
                let unmatched = CheckpointError::UnmatchedMark {
                    offset: offset as u64,
                };
                let (_, cut, _) = open
                    .take()
                    .filter(|(begin, ..)| mark == begin.committed() || mark == begin.aborted())
                    .ok_or(RestoreError::Checkpoint(unmatched))?;
                if mark.kind() == MarkKind::Committed {
                    unsealed.drain(..cut);
                }
            }
        }
        offset += consumed;
    }
    Ok(Log { unsealed, open })
}
