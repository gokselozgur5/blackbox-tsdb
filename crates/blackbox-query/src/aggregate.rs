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
    if row.min.is_nan() || value.is_nan() {
        row.min = f64::NAN;
        row.max = f64::NAN;
    } else {
        row.min = row.min.min(value);
        row.max = row.max.max(value);
    }
}
