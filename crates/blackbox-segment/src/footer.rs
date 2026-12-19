//! Validation for the immutable segment layout.

use crate::blocks::{crc32c, validate_block, SeriesId};
use crate::directory::{BlockDirectory, DirectoryEntry, ENTRY_LEN};

const HEADER_LEN: usize = 32;
const FOOTER_LEN: usize = 16;
/// The checksum-verified metadata at the start of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentHeader {
    pub flags: u16,
    pub min_t_ns: i64,
    pub max_t_ns: i64,
    pub block_count: u32,
}

/// An invalid immutable segment image.
#[derive(Debug, PartialEq, Eq)]
pub enum SegmentError {
    InvalidLength,
    InvalidHeaderMagic,
    InvalidFooterMagic,
    InvalidDirectoryOffset,
    DirectoryChecksumMismatch,
    UnsupportedVersion(u16),
    HeaderChecksumMismatch,
    InvertedTimeBounds,
    BlockCountMismatch,
    BlockRegionHasGaps,
    BlockMetadataMismatch {
        offset: u32,
    },
    SegmentTimeBoundsMismatch,
    Directory(crate::directory::DirectoryError),
    Block {
        offset: u32,
        error: crate::blocks::BlockError,
    },
}

impl std::fmt::Display for SegmentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidLength => f.write_str("invalid segment length"),
            Self::InvalidHeaderMagic => f.write_str("invalid segment header magic"),
            Self::InvalidFooterMagic => f.write_str("invalid segment footer magic"),
            Self::InvalidDirectoryOffset => f.write_str("invalid segment directory offset"),
            Self::DirectoryChecksumMismatch => f.write_str("segment directory CRC mismatch"),
            Self::UnsupportedVersion(version) => write!(f, "unsupported segment version {version}"),
            Self::HeaderChecksumMismatch => f.write_str("segment header CRC mismatch"),
            Self::InvertedTimeBounds => f.write_str("inverted segment time bounds"),
            Self::BlockCountMismatch => f.write_str("directory does not match the block count"),
            Self::BlockRegionHasGaps => f.write_str("block region contains unindexed bytes"),
            Self::BlockMetadataMismatch { offset } => {
                write!(
                    f,
                    "directory metadata does not match the block at offset {offset}"
                )
            }
            Self::SegmentTimeBoundsMismatch => {
                f.write_str("segment bounds do not match the directory")
            }
            Self::Directory(error) => write!(f, "invalid segment directory: {error}"),
            Self::Block { offset, error } => write!(f, "invalid block at offset {offset}: {error}"),
        }
    }
}

impl std::error::Error for SegmentError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Directory(error) => Some(error),
            Self::Block { error, .. } => Some(error),
            _ => None,
        }
    }
}

impl SegmentHeader {
    /// Validate and read the fixed header at the beginning of an image.
    pub fn parse(image: &[u8]) -> Result<Self, SegmentError> {
        let bytes = image.get(..HEADER_LEN).ok_or(SegmentError::InvalidLength)?;
        if &bytes[..4] != b"BSEG" {
            return Err(SegmentError::InvalidHeaderMagic);
        }
        let stored = u32::from_le_bytes(bytes[28..32].try_into().unwrap());
        if crc32c(&bytes[..28]) != stored {
            return Err(SegmentError::HeaderChecksumMismatch);
        }
        let version = u16::from_le_bytes(bytes[4..6].try_into().unwrap());
        if version != 1 {
            return Err(SegmentError::UnsupportedVersion(version));
        }
        let min_t_ns = i64::from_le_bytes(bytes[8..16].try_into().unwrap());
        let max_t_ns = i64::from_le_bytes(bytes[16..24].try_into().unwrap());
        if min_t_ns > max_t_ns {
            return Err(SegmentError::InvertedTimeBounds);
        }
        Ok(Self {
            flags: u16::from_le_bytes(bytes[6..8].try_into().unwrap()),
            min_t_ns,
            max_t_ns,
            block_count: u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
        })
    }
}

/// The checked directory location stored at the end of a segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentFooter {
    pub index_offset: u32,
}

impl SegmentFooter {
    /// Validate the footer and the CRC-32C of the directory bytes it identifies.
    pub fn parse(image: &[u8]) -> Result<Self, SegmentError> {
        let footer_start = image
            .len()
            .checked_sub(FOOTER_LEN)
            .filter(|&start| start >= HEADER_LEN)
            .ok_or(SegmentError::InvalidLength)?;
        let bytes = &image[footer_start..];
        if &bytes[12..] != b"GESB" {
            return Err(SegmentError::InvalidFooterMagic);
        }
        let offset = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        let index_offset =
            u32::try_from(offset).map_err(|_| SegmentError::InvalidDirectoryOffset)?;
        let start = index_offset as usize;
        if !(HEADER_LEN..=footer_start).contains(&start) {
            return Err(SegmentError::InvalidDirectoryOffset);
        }
        let stored = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        if crc32c(&image[start..footer_start]) != stored {
            return Err(SegmentError::DirectoryChecksumMismatch);
        }
        Ok(Self { index_offset })
    }
}

pub(crate) fn read_directory(
    image: &[u8],
    block_count: u32,
) -> Result<BlockDirectory, SegmentError> {
    let region = HEADER_LEN as u32..SegmentFooter::parse(image)?.index_offset;
    let bytes = &image[region.end as usize..image.len() - FOOTER_LEN];
    if bytes.len() as u64 != u64::from(block_count) * ENTRY_LEN as u64 {
        return Err(SegmentError::BlockCountMismatch);
    }
    let directory =
        BlockDirectory::from_bytes(bytes, region.clone()).map_err(SegmentError::Directory)?;
    if !directory.covers(region.end - region.start) {
        return Err(SegmentError::BlockRegionHasGaps);
    }
    Ok(directory)
}

/// A checked index and header for a borrowed immutable segment.
#[derive(Debug)]
pub struct SegmentView<'a> {
    image: &'a [u8],
    header: SegmentHeader,
    directory: BlockDirectory,
}

impl<'a> SegmentView<'a> {
    /// Validate the complete image before exposing its contents.
    pub fn open(image: &'a [u8]) -> Result<Self, SegmentError> {
        let header = SegmentHeader::parse(image)?;
        let directory = read_directory(image, header.block_count)?;
        let mut bounds = (i64::MAX, i64::MIN);
        for entry in directory.entries() {
            let (_, times) = validate_entry(entry, block_bytes(image, entry))?;
            bounds = (bounds.0.min(times.0), bounds.1.max(times.1));
        }
        if header.block_count != 0 && bounds != (header.min_t_ns, header.max_t_ns) {
            return Err(SegmentError::SegmentTimeBoundsMismatch);
        }
        Ok(Self {
            image,
            header,
            directory,
        })
    }

    /// Validated segment metadata.
    pub fn header(&self) -> SegmentHeader {
        self.header
    }

    /// Borrow the checked block bytes in directory order.
    pub fn blocks(&self) -> impl Iterator<Item = (&DirectoryEntry, &'a [u8])> {
        self.directory
            .entries()
            .iter()
            .map(|entry| (entry, block_bytes(self.image, entry)))
    }

    /// Create an independent cursor over blocks intersecting the inclusive range.
    ///
    /// The cursor yields whole blocks in directory order without allocating or
    /// copying their bytes. An inverted range produces an empty cursor.
    pub fn cursor(
        &self,
        series_id: SeriesId,
        start_ns: i64,
        end_ns: i64,
    ) -> impl Iterator<Item = (&DirectoryEntry, &'a [u8])> {
        self.directory
            .select(series_id, start_ns, end_ns)
            .map(move |entry| (entry, block_bytes(self.image, entry)))
    }

    /// Validated sparse index.
    pub fn directory(&self) -> &BlockDirectory {
        &self.directory
    }
}

pub(crate) fn block_bytes<'a>(image: &'a [u8], entry: &DirectoryEntry) -> &'a [u8] {
    let start = entry.offset as usize;
    &image[start..start + entry.len as usize]
}

pub(crate) fn validate_entry(
    entry: &DirectoryEntry,
    bytes: &[u8],
) -> Result<(crate::blocks::BlockHeader, (i64, i64)), SegmentError> {
    let (block, times) = validate_block(bytes).map_err(|error| SegmentError::Block {
        offset: entry.offset,
        error,
    })?;
    if block.series_id != entry.series_id
        || block.sample_count != entry.sample_count
        || times != (entry.min_t_ns, entry.max_t_ns)
    {
        return Err(SegmentError::BlockMetadataMismatch {
            offset: entry.offset,
        });
    }
    Ok((block, times))
}
