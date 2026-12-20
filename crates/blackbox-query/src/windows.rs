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

/// Map one timestamp onto the origin-aligned window of the given width.
///
/// The left edge is `origin_ns` plus a floor-division multiple of `width`,
/// so samples on either side of the origin stay in half-open buckets.
/// Intermediate arithmetic uses a wider integer so an unrepresentable edge
/// is rejected before a signed wrap.
///
/// # Errors
///
/// Returns [`WindowError::NonPositiveWidth`] when `width` is zero or negative.
/// Returns [`WindowError::Overflow`] when either edge does not fit in `i64`.
pub fn window_origin(t_ns: i64, width: i64, origin_ns: i64) -> Result<Window, WindowError> {
    if width <= 0 {
        return Err(WindowError::NonPositiveWidth { width });
    }
    let delta = i128::from(t_ns) - i128::from(origin_ns);
    let width_i = i128::from(width);
    let left = i128::from(origin_ns) + delta.div_euclid(width_i) * width_i;
    let right = left + width_i;
    let overflow = WindowError::Overflow { t_ns, width };
    let left_ns = i64::try_from(left).map_err(|_| overflow)?;
    let right_ns = i64::try_from(right).map_err(|_| overflow)?;
    Ok(Window { left_ns, right_ns })
}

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
    window_origin(t_ns, width, 0)
}

/// Partition a timestamp column into one window per sample.
///
/// The input slice is left unchanged. The first mapping error is returned
/// and no partial window list is produced.
pub fn partition(timestamps: &[i64], width: i64) -> Result<Vec<Window>, WindowError> {
    partition_origin(timestamps, width, 0)
}

/// Partition a timestamp column into origin-aligned windows.
///
/// The input slice is left unchanged. The first mapping error is returned
/// and no partial window list is produced.
pub fn partition_origin(
    timestamps: &[i64],
    width: i64,
    origin_ns: i64,
) -> Result<Vec<Window>, WindowError> {
    timestamps
        .iter()
        .map(|&t_ns| window_origin(t_ns, width, origin_ns))
        .collect()
}
