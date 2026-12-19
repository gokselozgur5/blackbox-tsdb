//! Sparse index entries for immutable segment blocks.

use crate::blocks::SeriesId;

/// The size of one little-endian entry in the segment index.
pub const ENTRY_LEN: usize = 32;

/// Block metadata with inclusive timestamps and an absolute file offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub series_id: SeriesId,
    pub sample_count: u32,
    pub min_t_ns: i64,
    pub max_t_ns: i64,
    pub offset: u32,
    pub len: u32,
}

impl DirectoryEntry {
    /// Encode the entry fields in their on-disk order.
    pub fn to_bytes(self) -> [u8; ENTRY_LEN] {
        let mut bytes = [0; ENTRY_LEN];
        bytes[0..4].copy_from_slice(&self.series_id.0.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.sample_count.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.min_t_ns.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.max_t_ns.to_le_bytes());
        bytes[24..28].copy_from_slice(&self.offset.to_le_bytes());
        bytes[28..32].copy_from_slice(&self.len.to_le_bytes());
        bytes
    }

    /// Decode one entry. Validate the complete directory before using its offsets.
    pub fn from_bytes(bytes: [u8; ENTRY_LEN]) -> Self {
        let u32_at = |start| u32::from_le_bytes(bytes[start..][..4].try_into().unwrap());
        let i64_at = |start| i64::from_le_bytes(bytes[start..][..8].try_into().unwrap());
        Self {
            series_id: SeriesId(u32_at(0)),
            sample_count: u32_at(4),
            min_t_ns: i64_at(8),
            max_t_ns: i64_at(16),
            offset: u32_at(24),
            len: u32_at(28),
        }
    }
}

/// A malformed entry or directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectoryError {
    InvalidByteLength,
    InvalidBlockRegion,
    EmptyBlock { offset: u32 },
    InvertedTimeBounds { offset: u32 },
    ExtentOverflow { offset: u32 },
    ExtentOutsideBlockRegion { offset: u32 },
    OverlappingExtents { offset: u32 },
    AllocationFailed,
}

impl std::fmt::Display for DirectoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::InvalidByteLength => f.write_str("directory contains a partial entry"),
            Self::InvalidBlockRegion => f.write_str("block region has inverted bounds"),
            Self::EmptyBlock { offset } => write!(f, "empty block at offset {offset}"),
            Self::InvertedTimeBounds { offset } => {
                write!(f, "inverted time bounds at offset {offset}")
            }
            Self::ExtentOverflow { offset } => write!(f, "extent overflows at offset {offset}"),
            Self::ExtentOutsideBlockRegion { offset } => {
                write!(f, "extent at offset {offset} lies outside the block region")
            }
            Self::OverlappingExtents { offset } => {
                write!(f, "overlapping extent at offset {offset}")
            }
            Self::AllocationFailed => f.write_str("could not allocate the block directory"),
        }
    }
}

impl std::error::Error for DirectoryError {}
