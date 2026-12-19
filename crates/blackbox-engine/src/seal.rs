use blackbox_segment::footer::{SegmentError, SegmentView};
use std::io::{self, Read, Write};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The result of comparing the destination with the complete expected image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Missing,
    Identical,
    Different,
}

/// Storage for one stable segment destination in a private directory.
///
/// The caller must exclude other writers for the entire publication attempt.
/// The destination may only contain images installed after a successful file sync.
pub trait SealStorage {
    /// Return the filesystem destination for the engine's reservation check.
    /// The path must remain stable throughout publication.
    fn destination_path(&self) -> Option<&Path> {
        None
    }

    /// Compare all bytes, including the length, when the destination exists.
    fn destination(&mut self, expected: &[u8]) -> io::Result<Destination>;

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
    Inspect(io::Error),
    Collision,
    Write(io::Error),
    FileSync(io::Error),
    Rename(io::Error),
    /// The renamed image is visible, but its persistence is unconfirmed.
    DirectorySync(io::Error),
}

/// Publish a complete segment before retiring the source represented by it.
///
/// The image must represent exactly the source retired by the callback.
/// Assign each source generation its own destination and keep its image stable
/// across retries.
/// Source retirement must be retryable if it can itself be interrupted.
pub fn seal<T>(
    storage: &mut impl SealStorage,
    image: &[u8],
    retire_source: impl FnOnce() -> T,
) -> Result<T, SealError> {
    SegmentView::open(image).map_err(SealError::InvalidImage)?;
    match storage.destination(image).map_err(SealError::Inspect)? {
        Destination::Different => return Err(SealError::Collision),
        Destination::Identical => {}
        Destination::Missing => {
            storage
                .temporary()
                .and_then(|file| file.write_all(image))
                .map_err(SealError::Write)?;
            storage.sync_file().map_err(SealError::FileSync)?;
            storage.rename().map_err(SealError::Rename)?;
        }
    }
    storage.sync_directory().map_err(SealError::DirectorySync)?;
    Ok(retire_source())
}

impl std::fmt::Display for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidImage(error) => write!(f, "invalid segment image: {error}"),
            Self::Inspect(error) => write!(f, "inspect segment destination: {error}"),
            Self::Collision => {
                f.write_str("segment destination is reserved or contains different bytes")
            }
            Self::Write(error) => write!(f, "write temporary segment: {error}"),
            Self::FileSync(error) => write!(f, "sync temporary segment: {error}"),
            Self::Rename(error) => write!(f, "rename temporary segment: {error}"),
            Self::DirectorySync(error) => write!(f, "sync segment directory: {error}"),
        }
    }
}

impl std::error::Error for SealError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidImage(error) => Some(error),
            Self::Inspect(error)
            | Self::Write(error)
            | Self::FileSync(error)
            | Self::Rename(error)
            | Self::DirectorySync(error) => Some(error),
            Self::Collision => None,
        }
    }
}

/// Filesystem storage for a segment and its reserved staging path.
pub struct FileSeal {
    destination: PathBuf,
    staging: Option<fs::File>,
}

impl FileSeal {
    /// Use a stable destination with a `.seg` extension.
    ///
    /// The parent directory must already exist and be private. The caller
    /// must serialize publication and reserve the corresponding `.seg.tmp`
    /// path for this segment.
    pub fn new(destination: PathBuf) -> Self {
        Self {
            destination,
            staging: None,
        }
    }

    fn discard_staging(&mut self) -> io::Result<()> {
        self.staging = None;
        match fs::remove_file(self.destination.with_extension("seg.tmp")) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

// Compare in bounded chunks so an idempotent retry needs no second image buffer.
fn matches_image(mut file: fs::File, expected: &[u8]) -> io::Result<bool> {
    let mut buffer = [0; 8192];
    for chunk in expected.chunks(buffer.len()) {
        let bytes = &mut buffer[..chunk.len()];
        match file.read_exact(bytes) {
            Ok(()) if bytes == chunk => {}
            Ok(()) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    match file.read_exact(&mut buffer[..1]) {
        Ok(()) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(true),
        Err(error) => Err(error),
    }
}

impl SealStorage for FileSeal {
    fn destination_path(&self) -> Option<&Path> {
        Some(&self.destination)
    }

    fn destination(&mut self, expected: &[u8]) -> io::Result<Destination> {
        if self.destination.extension().and_then(|ext| ext.to_str()) != Some("seg") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "segment destination must have a .seg extension",
            ));
        }
        match fs::symlink_metadata(&self.destination) {
            Ok(metadata) if metadata.is_file() && metadata.len() == expected.len() as u64 => {
                if matches_image(fs::File::open(&self.destination)?, expected)? {
                    // A complete published image makes its reserved staging file redundant.
                    self.discard_staging()?;
                    Ok(Destination::Identical)
                } else {
                    Ok(Destination::Different)
                }
            }
            Ok(_) => Ok(Destination::Different),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Destination::Missing),
            Err(error) => Err(error),
        }
    }

    fn temporary(&mut self) -> io::Result<&mut dyn Write> {
        let path = self.destination.with_extension("seg.tmp");
        self.discard_staging()?;
        Ok(self.staging.insert(fs::File::create_new(path)?))
    }

    fn sync_file(&mut self) -> io::Result<()> {
        let file = self.staging.as_ref().ok_or(io::ErrorKind::NotFound)?;
        file.sync_all()
    }

    fn rename(&mut self) -> io::Result<()> {
        let staging = self.destination.with_extension("seg.tmp");
        fs::rename(staging, &self.destination)
    }

    fn sync_directory(&mut self) -> io::Result<()> {
        let parent = self
            .destination
            .parent()
            .ok_or(io::ErrorKind::InvalidInput)?;
        // A single-component relative path has an empty parent.
        let directory = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        fs::File::open(directory)?.sync_all()
    }
}
