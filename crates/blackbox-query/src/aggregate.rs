//! Windowed minimum, maximum, sum and count.

use crate::windows::{Window, WindowError};

/// Minimum, maximum, sum and count for one occupied window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowAggregate {
    pub window: Window,
    pub min: f64,
    pub max: f64,
    pub sum: f64,
    pub count: u64,
}

/// An error returned when a column cannot be aggregated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AggregateError {
    /// Timestamp and value columns have different lengths.
    LengthMismatch { timestamps: usize, values: usize },
    /// A timestamp could not be placed in a window.
    Window(WindowError),
}

impl std::fmt::Display for AggregateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::LengthMismatch { timestamps, values } => {
                write!(
                    f,
                    "timestamp column length {timestamps} differs from value column length {values}"
                )
            }
            Self::Window(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for AggregateError {}

/// An error returned when partial rows do not share one window grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombineError {
    /// A window differs in width or alignment from the first row's window.
    GridMismatch { expected: Window, found: Window },
}

impl std::fmt::Display for CombineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self::GridMismatch { expected, found } = *self;
        write!(f, "window {found:?} is not on the grid of {expected:?}")
    }
}

impl std::error::Error for CombineError {}

fn same_grid(a: Window, b: Window) -> bool {
    let width = |w: Window| i128::from(w.right_ns) - i128::from(w.left_ns);
    let offset = i128::from(b.left_ns) - i128::from(a.left_ns);
    width(a) == width(b) && offset.checked_rem(width(a)) == Some(0)
}

impl From<WindowError> for AggregateError {
    fn from(error: WindowError) -> Self {
        Self::Window(error)
    }
}

fn start(window: Window, value: f64) -> WindowAggregate {
    WindowAggregate {
        window,
        min: value,
        max: value,
        sum: value,
        count: 1,
    }
}

fn observe(row: &mut WindowAggregate, value: f64) {
    row.count += 1;
    row.sum += value;
    widen(row, value, value);
}

fn widen(row: &mut WindowAggregate, min: f64, max: f64) {
    if row.min.is_nan() || min.is_nan() || max.is_nan() {
        row.min = f64::NAN;
        row.max = f64::NAN;
    } else {
        row.min = row.min.min(min);
        row.max = row.max.max(max);
    }
}

/// Accumulate minimum, maximum, sum and count for each occupied window.
///
/// Timestamps must be nondecreasing. Input slices are left unchanged.
/// Empty columns return no rows. Every value is counted, including NaN and
/// infinities. A NaN observation makes that window minimum and maximum NaN.
/// Infinities participate in extrema and IEEE-754 summation. A trailing
/// partial window is kept. Windows with no samples are omitted.
///
/// # Errors
///
/// Returns [`AggregateError::LengthMismatch`] when the columns differ in length.
/// Returns [`AggregateError::Window`] when the width is not positive or a
/// window edge overflows `i64`.
pub fn aggregate(
    timestamps: &[i64],
    values: &[f64],
    width: i64,
) -> Result<Vec<WindowAggregate>, AggregateError> {
    if timestamps.len() != values.len() {
        return Err(AggregateError::LengthMismatch {
            timestamps: timestamps.len(),
            values: values.len(),
        });
    }
    if timestamps.is_empty() {
        if width <= 0 {
            return Err(WindowError::NonPositiveWidth { width }.into());
        }
        return Ok(Vec::new());
    }
    let mut rows = Vec::new();
    let mut current = None;
    for (&t_ns, &value) in timestamps.iter().zip(values) {
        let window = crate::windows::window(t_ns, width)?;
        rows.extend(step(&mut current, window, value));
    }
    rows.extend(current);
    Ok(rows)
}

/// Add one sample to the open row, returning the row the sample closes.
fn step(open: &mut Option<WindowAggregate>, window: Window, value: f64) -> Option<WindowAggregate> {
    match open {
        Some(row) if row.window == window => {
            observe(row, value);
            None
        }
        _ => open.replace(start(window, value)),
    }
}

/// An error returned when a saved state cannot continue a query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContinuationError {
    /// The requested window width differs from the saved one.
    WidthMismatch { saved: i64, requested: i64 },
}

impl std::fmt::Display for ContinuationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self::WidthMismatch { saved, requested } = *self;
        write!(f, "saved window width {saved} differs from {requested}")
    }
}

impl std::error::Error for ContinuationError {}

/// Aggregation over a column that arrives in pages.
///
/// The window still open at the end of a page is carried into the next one.
/// A clone of this value is the saved continuation.
#[derive(Clone, Debug, PartialEq)]
pub struct PartialAggregate {
    width: i64,
    open: Option<WindowAggregate>,
}

impl PartialAggregate {
    /// Start a paged aggregation with the given window width.
    ///
    /// # Errors
    ///
    /// Returns [`AggregateError::Window`] when the width is not positive.
    pub fn new(width: i64) -> Result<Self, AggregateError> {
        if width <= 0 {
            return Err(WindowError::NonPositiveWidth { width }.into());
        }
        Ok(Self { width, open: None })
    }

    /// Continue from this saved state with the settings of the next request.
    ///
    /// # Errors
    ///
    /// Returns [`ContinuationError::WidthMismatch`] when `width` differs from
    /// the width the state was started with.
    pub fn resume(&self, width: i64) -> Result<Self, ContinuationError> {
        if width != self.width {
            return Err(ContinuationError::WidthMismatch {
                saved: self.width,
                requested: width,
            });
        }
        Ok(self.clone())
    }

    /// Add one page and return the windows it closes.
    ///
    /// Timestamps must be nondecreasing within and across pages. Values are
    /// accumulated as in [`aggregate`], one sample at a time, so the rows of
    /// all pages and [`Self::finish`] equal one pass over the whole column.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`aggregate`]. The saved state is then unchanged.
    pub fn push(
        &mut self,
        timestamps: &[i64],
        values: &[f64],
    ) -> Result<Vec<WindowAggregate>, AggregateError> {
        if timestamps.len() != values.len() {
            return Err(AggregateError::LengthMismatch {
                timestamps: timestamps.len(),
                values: values.len(),
            });
        }
        let mut open = self.open;
        let mut rows = Vec::new();
        for (&t_ns, &value) in timestamps.iter().zip(values) {
            let window = crate::windows::window(t_ns, self.width)?;
            rows.extend(step(&mut open, window, value));
        }
        self.open = open;
        Ok(rows)
    }

    /// Emit the open window at end of input.
    ///
    /// The window is removed from this value, so a second call returns `None`.
    pub fn finish(&mut self) -> Option<WindowAggregate> {
        self.open.take()
    }
}

/// Combine partial rows produced by [`aggregate`] over pieces of one column.
///
/// Rows for the same window become one row, ordered by window. An empty
/// fragment contributes nothing. A NaN extremum stays NaN.
///
/// Count, minimum and maximum are exactly those of one pass over the column.
/// Sums are added in fragment order, so inexact sums may round differently from
/// one pass. For a window of `n` finite values `x_i`, where no intermediate sum
/// overflows, `|combined - single| <= 2 * (n - 1) * u * sum(|x_i|)` with
/// `u = f64::EPSILON / 2`.
///
/// # Errors
///
/// Returns [`CombineError::GridMismatch`] when two rows differ in window width
/// or alignment, or a window has zero width. No rows are returned then.
pub fn combine(fragments: &[Vec<WindowAggregate>]) -> Result<Vec<WindowAggregate>, CombineError> {
    let mut rows = std::collections::BTreeMap::new();
    let mut grid = None;
    for &part in fragments.iter().flatten() {
        let expected = *grid.get_or_insert(part.window);
        if !same_grid(expected, part.window) {
            let found = part.window;
            return Err(CombineError::GridMismatch { expected, found });
        }
        rows.entry(part.window.left_ns)
            .and_modify(|row: &mut WindowAggregate| {
                row.count += part.count;
                row.sum += part.sum;
                widen(row, part.min, part.max);
            })
            .or_insert(part);
    }
    Ok(rows.into_values().collect())
}
