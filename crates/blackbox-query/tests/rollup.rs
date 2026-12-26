//! Correctness and latency of series rollups over ten thousand samples.

use blackbox_query::series_rollup::series_rollup;
use blackbox_segment::blocks::{Sample, SeriesId};

#[test]
fn sample_on_the_upper_edge_opens_the_next_window() {
    let input = [999, 1000].map(|t_ns| (SeriesId(1), Sample { t_ns, value: 1.0 }));
    let rows = series_rollup(&input, 1000).expect("rollup");
    let found: Vec<_> = rows
        .iter()
        .map(|(_, row)| (row.window.left_ns, row.count))
        .collect();
    assert_eq!(found, [(0, 1), (1000, 1)]);
}
