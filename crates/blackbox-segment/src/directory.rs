//! Sparse index entries for immutable segment blocks.

use crate::blocks::SeriesId;
use std::ops::Range;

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

/// A complete, validated segment index ordered by series and minimum timestamp.
#[derive(Debug, PartialEq, Eq)]
pub struct BlockDirectory {
    entries: Vec<DirectoryEntry>,
}

impl BlockDirectory {
    /// Validate entries against the half-open region reserved for block data.
    ///
    /// All extent endpoints must be representable as 32-bit file offsets.
    pub fn new(
        mut entries: Vec<DirectoryEntry>,
        block_region: Range<u32>,
    ) -> Result<Self, DirectoryError> {
        if block_region.start > block_region.end {
            return Err(DirectoryError::InvalidBlockRegion);
        }
        entries.sort_unstable_by_key(|entry| entry.offset);
        let mut previous_end = block_region.start;
        for entry in &entries {
            let offset = entry.offset;
            if entry.len == 0 || entry.sample_count == 0 {
                return Err(DirectoryError::EmptyBlock { offset });
            }
            if entry.min_t_ns > entry.max_t_ns {
                return Err(DirectoryError::InvertedTimeBounds { offset });
            }
            let end = offset
                .checked_add(entry.len)
                .ok_or(DirectoryError::ExtentOverflow { offset })?;
            if offset < block_region.start || end > block_region.end {
                return Err(DirectoryError::ExtentOutsideBlockRegion { offset });
            }
            if offset < previous_end {
                return Err(DirectoryError::OverlappingExtents { offset });
            }
            previous_end = end;
        }
        entries.sort_unstable_by_key(|entry| (entry.series_id, entry.min_t_ns, entry.offset));
        Ok(Self { entries })
    }

    /// Parse the index entries and validate them before exposing any offsets.
    ///
    /// The caller supplies the block region established by the segment framing.
    pub fn from_bytes(bytes: &[u8], block_region: Range<u32>) -> Result<Self, DirectoryError> {
        let (chunks, remainder) = bytes.as_chunks::<ENTRY_LEN>();
        if !remainder.is_empty() {
            return Err(DirectoryError::InvalidByteLength);
        }
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(chunks.len())
            .map_err(|_| DirectoryError::AllocationFailed)?;
        entries.extend(chunks.iter().copied().map(DirectoryEntry::from_bytes));
        Self::new(entries, block_region)
    }

    /// Check that the nonoverlapping entries cover the region used to validate them.
    pub(crate) fn covers(&self, byte_len: u32) -> bool {
        self.entries
            .iter()
            .map(|entry| u64::from(entry.len))
            .sum::<u64>()
            == u64::from(byte_len)
    }

    /// Select blocks for one series that intersect the inclusive time range.
    ///
    /// An inverted query returns no entries.
    pub fn select(
        &self,
        series_id: SeriesId,
        start_ns: i64,
        end_ns: i64,
    ) -> impl Iterator<Item = &DirectoryEntry> {
        let first = self
            .entries
            .partition_point(|entry| entry.series_id < series_id);
        let candidates = &self.entries[first..];
        let end = if start_ns <= end_ns {
            candidates
                .partition_point(|entry| entry.series_id == series_id && entry.min_t_ns <= end_ns)
        } else {
            0
        };
        candidates[..end]
            .iter()
            .filter(move |entry| entry.max_t_ns >= start_ns)
    }

    /// Entries in series, minimum timestamp, and offset order.
    pub fn entries(&self) -> &[DirectoryEntry] {
        &self.entries
    }
}
