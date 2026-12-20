//! Compensated windowed accumulation for cancellation-heavy sums.

use crate::aggregate::WindowAggregate;
use crate::windows::Window;

/// Neumaier sum with an explicit nonfinite policy.
///
/// Finite values keep a running compensation term. A NaN or infinity drops
/// that term and continues with IEEE-754 addition, so NaN poisons the sum
/// and infinities follow IEEE-754 rules, including `inf + -inf = NaN`.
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
        if self.sum.abs() >= value.abs() {
            self.corr += (self.sum - next) + value;
        } else {
            self.corr += (value - next) + self.sum;
        }
        self.sum = next;
    }

    fn total(&self) -> f64 {
        self.sum + self.corr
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
