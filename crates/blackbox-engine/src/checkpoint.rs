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
    /// The file that an open seal names holds another image.
    ImageMismatch(PathBuf),
    /// This file holds the image of a seal that was retried as another file,
    /// so reading it could return its samples twice.
    ReplacedSeal(PathBuf),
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
    /// Unresolved begin marks that a begin mark of another name or image replaced.
    replaced: Vec<SealMark>,
    /// Unresolved begin marks that were retried with the same name and image.
    retried: Vec<SealMark>,
    /// The begin marks of the committed seals.
    committed: Vec<SealMark>,
}

impl Log {
    /// Decides an open seal from the supplied files. It happened if the file it
    /// names holds its image, whose samples are then dropped, and did not happen
    /// if no file has that name. Returns the mark and the index of the file.
    /// Refuses a file that holds the image of a replaced seal, and more files of
    /// a retried seal than the log committed, or than one when it committed none.
    pub(crate) fn decide(
        &mut self,
        paths: &[PathBuf],
        images: &[Vec<u8>],
    ) -> Result<Option<(SealMark, Option<usize>)>, CheckpointError> {
        for mark in &self.replaced {
            let name = Some(OsStr::new(mark.name()));
            let holds = |i: &usize| paths[*i].file_name() == name && mark.names_image(&images[*i]);
            if let Some(i) = (0..paths.len()).find(holds) {
                return Err(CheckpointError::ReplacedSeal(paths[i].clone()));
            }
        }
        for mark in &self.retried {
            let name = Some(OsStr::new(mark.name()));
            let holds = |i: &usize| paths[*i].file_name() == name && mark.names_image(&images[*i]);
            let seals = self.committed.iter().filter(|seal| *seal == mark).count();
            if let Some(i) = (0..paths.len()).filter(holds).nth(seals.max(1)) {
                return Err(CheckpointError::ReplacedSeal(paths[i].clone()));
            }
        }
        let Some((mark, cut, _)) = self.open.take() else {
            return Ok(None);
        };
        let name = Some(OsStr::new(mark.name()));
        let mut named = (0..paths.len()).filter(|&i| paths[i].file_name() == name);
        let index = named.clone().find(|&i| mark.names_image(&images[i]));
        if index.is_some() {
            self.unsealed.drain(..cut);
        } else if let Some(other) = named.next() {
            return Err(CheckpointError::ImageMismatch(paths[other].clone()));
        }
        Ok(Some((mark, index)))
    }
}

/// Records the decision on an open seal in the log, after making the file of a
/// seal that happened durable.
pub(crate) fn settle<B: AppendIo + ?Sized>(
    wal: &mut B,
    mark: &SealMark,
    file: Option<(&Path, &[u8])>,
) -> Result<(), CheckpointError> {
    let mut appender = WalAppender::open(wal).map_err(CheckpointError::Mark)?;
    let record = if let Some((path, image)) = file {
        let mut storage = FileSeal::new(path.to_path_buf());
        seal(&mut storage, image, || ()).map_err(|error| match error {
            SealError::Collision => CheckpointError::ImageMismatch(path.to_path_buf()),
            error => error.into(),
        })?;
        mark.committed()
    } else {
        mark.aborted()
    };
    appender.append_mark(&record).map_err(CheckpointError::Mark)
}

/// Reads the records of a log whose header has been checked.
pub(crate) fn scan(wal: &[u8]) -> Result<Log, RestoreError> {
    let mut unsealed = Vec::new();
    // The last unresolved begin mark, the samples before it and its offset.
    let mut open: Option<(SealMark, usize, u64)> = None;
    let mut replaced: Vec<SealMark> = Vec::new();
    let mut retried = Vec::new();
    let mut committed: Vec<SealMark> = Vec::new();
    let mut offset = WAL_HEADER_LEN;
    while offset < wal.len() {
        let (record, consumed) =
            decode_record(&wal[offset..], offset as u64).map_err(RestoreError::Wal)?;
        match record {
            WalRecord::Sample(series, sample) => unsealed.push((series, sample)),
            WalRecord::Mark(mark) if mark.kind() == MarkKind::Begin => {
                // Two begin marks are one seal when both the name and the image match.
                let same = |earlier: &SealMark| {
                    earlier.name() == mark.name() && earlier.committed() == mark.committed()
                };
                if replaced.iter().any(same) || open.as_ref().is_some_and(|(e, ..)| same(e)) {
                    retried.push(mark.clone());
                }
                replaced.retain(|earlier| !same(earlier));
                let next = (mark, unsealed.len(), offset as u64);
                if let Some((earlier, ..)) = open.replace(next.clone()) {
                    // A file that an earlier commit published is read for that commit.
                    let image = earlier.committed();
                    let published = committed.iter().any(|seal| seal.committed() == image);
                    let same = earlier.name() == next.0.name() && image == next.0.committed();
                    if !same && !published {
                        replaced.push(earlier);
                    }
                }
            }
            WalRecord::Mark(mark) => {
                let unmatched = CheckpointError::UnmatchedMark {
                    offset: offset as u64,
                };
                let (begin, cut, _) = open
                    .take()
                    .filter(|(begin, ..)| mark == begin.committed() || mark == begin.aborted())
                    .ok_or(RestoreError::Checkpoint(unmatched))?;
                if mark.kind() == MarkKind::Committed {
                    unsealed.drain(..cut);
                    committed.push(begin);
                }
            }
        }
        offset += consumed;
    }
    Ok(Log {
        unsealed,
        open,
        replaced,
        retried,
        committed,
    })
}
