//! Correctness and latency of series rollups over ten thousand samples.

use blackbox_query::aggregate::WindowAggregate;
use blackbox_query::merge::MergedSample;
use blackbox_query::series_rollup::{series_rollup, SeriesRollup};
use blackbox_query::windows::Window;
use blackbox_segment::blocks::{Sample, SeriesId};
use std::hint::black_box;
use std::time::{Duration, Instant};

const SAMPLES: i64 = 10_000;
const SERIES: u32 = 3;
const WIDTH: i64 = 100;
const WARM_UPS: usize = 50;
const RUNS: usize = 500;
const LIMIT: Duration = Duration::from_millis(1);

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

/// Interleaved series with integral values, so that sums are exact.
fn workload() -> Vec<MergedSample> {
    (0..SAMPLES)
        .map(|t_ns| {
            let series = SeriesId((t_ns % i64::from(SERIES)) as u32);
            let value = ((t_ns * 37) % 101 - 50) as f64;
            (series, Sample { t_ns, value })
        })
        .collect()
}

/// Reference rows from a plain scalar loop, independent of `aggregate`.
fn scalar_rows(input: &[MergedSample]) -> Vec<SeriesRollup> {
    let mut rows: Vec<SeriesRollup> = Vec::new();
    for series in (0..SERIES).map(SeriesId) {
        for &(_, sample) in input.iter().filter(|(id, _)| *id == series) {
            let left_ns = sample.t_ns - sample.t_ns.rem_euclid(WIDTH);
            let window = Window {
                left_ns,
                right_ns: left_ns + WIDTH,
            };
            match rows.last_mut() {
                Some((id, row)) if *id == series && row.window == window => {
                    row.min = row.min.min(sample.value);
                    row.max = row.max.max(sample.value);
                    row.sum += sample.value;
                    row.count += 1;
                }
                _ => rows.push((
                    series,
                    WindowAggregate {
                        window,
                        min: sample.value,
                        max: sample.value,
                        sum: sample.value,
                        count: 1,
                    },
                )),
            }
        }
    }
    rows
}

fn assert_same_rows(actual: &[SeriesRollup], expected: &[SeriesRollup]) {
    for index in 0..actual.len().max(expected.len()) {
        let (got, want) = (actual.get(index), expected.get(index));
        assert_eq!(got, want, "first differing row is {index}");
    }
}

#[test]
fn ten_thousand_samples_match_the_scalar_loop() {
    let input = workload();
    assert_eq!(input.len(), 10_000);
    let rows = series_rollup(&input, WIDTH).expect("rollup");
    assert_same_rows(&rows, &scalar_rows(&input));
}

#[test]
fn p99_latency_of_repeated_rollups_stays_under_one_millisecond() {
    let input = workload();
    let expected = scalar_rows(&input);
    let call = || series_rollup(black_box(&input), black_box(WIDTH)).expect("rollup");
    for _ in 0..WARM_UPS {
        black_box(call());
    }
    let mut times = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let start = Instant::now();
        let rows = black_box(call());
        times.push(start.elapsed());
        assert_same_rows(&rows, &expected);
    }
    times.sort_unstable();
    let p50 = times[RUNS / 2 - 1];
    let p99 = times[(RUNS * 99).div_ceil(100) - 1];
    println!(
        "target {}-{}, {SAMPLES} samples, {SERIES} series, width {WIDTH}, \
         {WARM_UPS} warm-ups, {RUNS} runs, p50 {p50:?}, p99 {p99:?}, max {:?}",
        std::env::consts::ARCH,
        std::env::consts::OS,
        times[RUNS - 1]
    );
    // Unoptimized builds report the distribution without enforcing the limit.
    if !cfg!(debug_assertions) {
        assert!(p99 < LIMIT, "p99 {p99:?} is not below {LIMIT:?}");
    }
}
