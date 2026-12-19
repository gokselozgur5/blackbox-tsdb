use blackbox_segment::footer::{SegmentError, SegmentView};
use std::io::{self, Write};

/// Storage for one stable segment destination in a private directory.
pub trait SealStorage {
    /// Open a fresh staging file, discarding any incomplete staging data.
    fn temporary(&mut self) -> io::Result<&mut dyn Write>;
    fn sync_file(&mut self) -> io::Result<()>;
    /// Atomically rename staging to the destination on the same filesystem.
    /// An error must leave the destination unchanged.
    fn rename(&mut self) -> io::Result<()>;
    fn sync_directory(&mut self) -> io::Result<()>;
}

#[derive(Debug)]
pub enum SealError {
    InvalidImage(SegmentError),
    Write(io::Error),
    FileSync(io::Error),
    Rename(io::Error),
    /// The renamed image is visible, but its persistence is unconfirmed.
    DirectorySync(io::Error),
}

/// Publish a complete segment before retiring the source represented by it.
pub fn seal<T>(
    storage: &mut impl SealStorage,
    image: &[u8],
    retire_source: impl FnOnce() -> T,
) -> Result<T, SealError> {
    SegmentView::open(image).map_err(SealError::InvalidImage)?;
    storage
        .temporary()
        .and_then(|file| file.write_all(image))
        .map_err(SealError::Write)?;
    storage.sync_file().map_err(SealError::FileSync)?;
    storage.rename().map_err(SealError::Rename)?;
    storage.sync_directory().map_err(SealError::DirectorySync)?;
    Ok(retire_source())
}
