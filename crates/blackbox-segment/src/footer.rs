//! Validation for the immutable segment layout.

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
    UnsupportedVersion(u16),
    HeaderChecksumMismatch,
    InvertedTimeBounds,
}

impl std::fmt::Display for SegmentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidLength => f.write_str("invalid segment length"),
            Self::InvalidHeaderMagic => f.write_str("invalid segment header magic"),
            Self::UnsupportedVersion(version) => write!(f, "unsupported segment version {version}"),
            Self::HeaderChecksumMismatch => f.write_str("segment header CRC mismatch"),
            Self::InvertedTimeBounds => f.write_str("inverted segment time bounds"),
        }
    }
}

impl std::error::Error for SegmentError {}
