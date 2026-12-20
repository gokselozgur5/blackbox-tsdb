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
