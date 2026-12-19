//! Validation for the immutable segment layout.

use crate::blocks::crc32c;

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
        }
    }
}

impl std::error::Error for SegmentError {}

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
