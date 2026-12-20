//! Compensated windowed accumulation for cancellation-heavy sums.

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

    fn total(self) -> f64 {
        self.sum + self.corr
    }
}
