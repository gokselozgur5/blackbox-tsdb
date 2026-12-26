//! Whole-column reduction.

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

/// Reduce a column to its count, minimum, maximum and sum.
///
/// The input is left unchanged. An empty column has count 0, sum 0.0 and no
/// extrema.
pub fn reduce(values: &[f64]) -> ColumnSummary {
    ColumnSummary {
        count: values.len() as u64,
        min: values.iter().copied().reduce(f64::min),
        max: values.iter().copied().reduce(f64::max),
        sum: values.iter().sum(),
    }
}
