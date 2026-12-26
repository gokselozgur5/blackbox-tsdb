//! Whole-column reduction in fixed-width lanes the compiler can vectorise.

/// Number of values reduced side by side.
pub const LANES: usize = 4;

/// Count, minimum, maximum and sum of one column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnSummary {
    pub count: u64,
    /// `None` when the column is empty.
    pub min: Option<f64>,
    /// `None` when the column is empty.
    pub max: Option<f64>,
    pub sum: f64,
}

#[derive(Clone, Copy)]
struct Lanes {
    min: [f64; LANES],
    max: [f64; LANES],
    sum: [f64; LANES],
    nan: [bool; LANES],
}

impl Lanes {
    #[inline]
    fn observe(&mut self, lane: usize, value: f64) {
        let (min, max) = (self.min[lane], self.max[lane]);
        self.min[lane] = if value < min { value } else { min };
        self.max[lane] = if value > max { value } else { max };
        self.sum[lane] += value;
        self.nan[lane] |= value.is_nan();
    }
}

/// Reduce a column to its count, minimum, maximum and sum.
///
/// The input is left unchanged. An empty column has count 0, sum 0.0 and no
/// extrema.
pub fn reduce(values: &[f64]) -> ColumnSummary {
    let mut lanes = Lanes {
        min: [f64::INFINITY; LANES],
        max: [f64::NEG_INFINITY; LANES],
        sum: [0.0; LANES],
        nan: [false; LANES],
    };
    let batches = values.chunks_exact(LANES);
    let tail = batches.remainder();
    for batch in batches {
        for (lane, &value) in batch.iter().enumerate() {
            lanes.observe(lane, value);
        }
    }
    for (lane, &value) in tail.iter().enumerate() {
        lanes.observe(lane, value);
    }
    finish(&lanes, values.len())
}

fn finish(lanes: &Lanes, len: usize) -> ColumnSummary {
    let nan = lanes.nan.contains(&true);
    let extremum = |all: [f64; LANES], pick: fn(f64, f64) -> f64| {
        let value = if nan {
            f64::NAN
        } else {
            all.into_iter().fold(all[0], pick)
        };
        (len > 0).then_some(value)
    };
    ColumnSummary {
        count: len as u64,
        min: extremum(lanes.min, f64::min),
        max: extremum(lanes.max, f64::max),
        sum: lanes.sum.iter().sum(),
    }
}
