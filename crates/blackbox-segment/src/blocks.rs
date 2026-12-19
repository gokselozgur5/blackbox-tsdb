//! Independent compressed series blocks.

/// The identifier stored in a segment block header.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeriesId(pub u32);

/// One timestamp and its binary64 measurement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub t_ns: i64,
    pub value: f64,
}

/// An error returned while encoding or validating a series block.
#[derive(Debug, PartialEq, Eq)]
pub enum BlockError {
    EmptyBlock,
    SampleCountOverflow,
    PayloadLengthOverflow,
    InvalidLength,
    InvalidSampleCount,
    NonzeroPadding,
    ChecksumMismatch { stored: u32, computed: u32 },
    AllocationFailed,
    TimestampEncode(blackbox_codec::DeltaError),
    ValueEncode(blackbox_codec::WriteError),
    TimestampDecode(blackbox_codec::UndeltaError),
    ValueDecode(blackbox_codec::UnwindowError),
}

impl std::fmt::Display for BlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyBlock => f.write_str("series block is empty"),
            Self::SampleCountOverflow => f.write_str("sample count exceeds u32"),
            Self::PayloadLengthOverflow => f.write_str("payload bit length exceeds u32"),
            Self::InvalidLength => f.write_str("invalid block or stream length"),
            Self::InvalidSampleCount => f.write_str("stream does not match the sample count"),
            Self::NonzeroPadding => f.write_str("stream padding contains nonzero bits"),
            Self::ChecksumMismatch { stored, computed } => {
                write!(f, "CRC mismatch ({stored:08x} != {computed:08x})")
            }
            Self::AllocationFailed => f.write_str("could not allocate series block storage"),
            Self::TimestampEncode(error) => write!(f, "timestamp encoding failed: {error}"),
            Self::ValueEncode(error) => write!(f, "value encoding failed: {error}"),
            Self::TimestampDecode(error) => write!(f, "timestamp decoding failed: {error}"),
            Self::ValueDecode(error) => write!(f, "value decoding failed: {error}"),
        }
    }
}

impl std::error::Error for BlockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::TimestampEncode(error) => Some(error),
            Self::ValueEncode(error) => Some(error),
            Self::TimestampDecode(error) => Some(error),
            Self::ValueDecode(error) => Some(error),
            _ => None,
        }
    }
}
