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
