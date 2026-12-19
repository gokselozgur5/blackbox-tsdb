#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeriesId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub t_ns: i64,
    pub value: f64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum StorageError {
    Io(std::io::ErrorKind),
    InvalidMagic,
    UnsupportedVersion(u16),
    CorruptFrame {
        offset: u64,
        expected_crc: u32,
        actual_crc: u32,
    },
    OutOfOrderTimestamp {
        series: SeriesId,
        prev_ns: i64,
        got_ns: i64,
    },
    BoundsViolation {
        offset: u64,
        len: usize,
    },
}
