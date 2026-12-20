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

/// Map one timestamp onto the epoch-aligned window of the given width.
///
/// Windows use floor division, so timestamps before the epoch keep a left
/// edge at or below the sample. The returned interval is half-open.
///
/// # Errors
///
/// Returns [`WindowError::NonPositiveWidth`] when `width` is zero or negative.
/// Returns [`WindowError::Overflow`] when either edge does not fit in `i64`.
pub fn window(t_ns: i64, width: i64) -> Result<Window, WindowError> {
    if width <= 0 {
        return Err(WindowError::NonPositiveWidth { width });
    }
    let left_ns = t_ns
        .div_euclid(width)
        .checked_mul(width)
        .ok_or(WindowError::Overflow { t_ns, width })?;
    let right_ns = left_ns
        .checked_add(width)
        .ok_or(WindowError::Overflow { t_ns, width })?;
    Ok(Window { left_ns, right_ns })
}

/// Partition a timestamp column into one window per sample.
///
/// The input slice is left unchanged. The first mapping error is returned
/// and no partial window list is produced.
pub fn partition(timestamps: &[i64], width: i64) -> Result<Vec<Window>, WindowError> {
    timestamps.iter().map(|&t_ns| window(t_ns, width)).collect()
}
