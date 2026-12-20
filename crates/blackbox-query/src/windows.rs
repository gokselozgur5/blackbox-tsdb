//! Deterministic rollup windows over timestamp columns.

/// A half-open rollup interval `[left_ns, right_ns)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub left_ns: i64,
    pub right_ns: i64,
}

/// An error returned when a timestamp cannot be placed in a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowError {
    /// The window width is zero or negative.
    NonPositiveWidth { width: i64 },
    /// A window edge does not fit in a signed 64-bit integer.
    Overflow { t_ns: i64, width: i64 },
}

impl std::fmt::Display for WindowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::NonPositiveWidth { width } => {
                write!(f, "window width {width} is not positive")
            }
            Self::Overflow { t_ns, width } => {
                write!(f, "window edge for {t_ns} with width {width} exceeds i64")
            }
        }
    }
}

impl std::error::Error for WindowError {}
