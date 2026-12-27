//! Compensated windowed accumulation for cancellation-heavy sums.

use crate::aggregate::{AggregateError, WindowAggregate};
use crate::windows::{Window, WindowError};

/// Neumaier sum with an explicit nonfinite policy.
///
/// Finite values keep a running compensation term. A NaN or infinity drops
/// that term and continues with IEEE-754 addition, so NaN poisons the sum
/// and infinities follow IEEE-754 rules, including `inf + -inf = NaN`.
/// A finite addition that overflows also drops the compensation term.
/// A sum without a correction is returned as it is, so a negative zero keeps
/// its sign.
struct CompensatedSum {
    sum: f64,
    corr: f64,
}

impl CompensatedSum {
    fn start(value: f64) -> Self {
        Self {
            sum: value,
            corr: 0.0,
        }
    }

    fn add(&mut self, value: f64) {
        if !self.sum.is_finite() || !value.is_finite() {
            self.sum += value;
            self.corr = 0.0;
            return;
        }
        let next = self.sum + value;
        if !next.is_finite() {
            self.sum = next;
            self.corr = 0.0;
            return;
        }
        if self.sum.abs() >= value.abs() {
            self.corr += (self.sum - next) + value;
        } else {
            self.corr += (value - next) + self.sum;
        }
        self.sum = next;
    }

    fn total(&self) -> f64 {
        if self.corr == 0.0 {
            self.sum
        } else {
            self.sum + self.corr
        }
    }
}

fn start(window: Window, value: f64) -> (WindowAggregate, CompensatedSum) {
    let acc = CompensatedSum::start(value);
    let row = WindowAggregate {
        window,
        min: value,
        max: value,
        sum: acc.total(),
        count: 1,
    };
    (row, acc)
}

fn observe(row: &mut WindowAggregate, acc: &mut CompensatedSum, value: f64) {
    row.count += 1;
    acc.add(value);
    if row.min.is_nan() || value.is_nan() {
        row.min = f64::NAN;
        row.max = f64::NAN;
    } else {
        row.min = row.min.min(value);
        row.max = row.max.max(value);
    }
}

fn finish(row: WindowAggregate, acc: CompensatedSum) -> WindowAggregate {
    WindowAggregate {
        sum: acc.total(),
        ..row
    }
}

/// Accumulate min, max, compensated sum and count per occupied window.
///
/// Count and extrema match [`crate::aggregate::aggregate`]. Finite sums use
/// Neumaier compensation. When the running sum or the next value is NaN or
/// infinite, or a finite addition overflows, the compensation term is dropped
/// and the sum continues with plain IEEE-754 addition, so a NaN stays and
/// `inf + -inf` gives NaN.
///
/// # Errors
///
/// Returns [`AggregateError::LengthMismatch`] on unequal column lengths.
/// Returns [`AggregateError::Window`] for a nonpositive width or overflow.
pub fn compensated(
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
    let mut current: Option<(WindowAggregate, CompensatedSum)> = None;
    for (&t_ns, &value) in timestamps.iter().zip(values) {
        let window = crate::windows::window(t_ns, width)?;
        match current.as_mut() {
            Some((row, acc)) if row.window == window => observe(row, acc, value),
            Some(_) => {
                let (row, acc) = current.take().expect("occupied window");
                rows.push(finish(row, acc));
                current = Some(start(window, value));
            }
            None => current = Some(start(window, value)),
        }
    }
    if let Some((row, acc)) = current {
        rows.push(finish(row, acc));
    }
    Ok(rows)
}
