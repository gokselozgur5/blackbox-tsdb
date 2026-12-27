//! Scan cost by phase over a sparse and an overlapping block layout.
//!
//! Run with `--release -- --nocapture` to print the timings.

use blackbox_query::aggregate::{aggregate, WindowAggregate};
use blackbox_segment::blocks::{decode_block, encode_block, Sample, SeriesId};
use blackbox_segment::directory::DirectoryEntry;
use blackbox_segment::views::{IndexedSegmentView, SegmentView};
use std::hint::black_box;
use std::time::Instant;

const ITERATIONS: u32 = 10_000;
const BATCHES: u32 = 100;

const SPARSE: [[i64; 2]; 3] = [[1, 2], [3, 4], [5, 6]];
const OVERLAPPING: [[i64; 2]; 3] = [[1, 4], [2, 5], [3, 6]];

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

/// One sealed segment of series 1; each block holds the two listed timestamps.
fn image(layout: [[i64; 2]; 3]) -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([1_i64, 6].into_iter().flat_map(i64::to_le_bytes));
    bytes.extend(3_u32.to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut entries = Vec::new();
    for times in layout {
        let samples = times.map(|t_ns| Sample {
            t_ns,
            value: t_ns as f64,
        });
        let block = encode_block(SeriesId(1), &samples).expect("block");
        entries.push(DirectoryEntry {
            series_id: SeriesId(1),
            sample_count: 2,
            min_t_ns: times[0],
            max_t_ns: times[1],
            offset: bytes.len() as u32,
            len: block.len() as u32,
        });
        bytes.extend(block);
    }
    let index = bytes.len();
    bytes.extend(entries.iter().flat_map(|entry| entry.to_bytes()));
    let crc = checksum(&bytes[index..]);
    bytes.extend((index as u64).to_le_bytes());
    bytes.extend(crc.to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

/// The reference result: a plain filter over the input samples.
fn expected() -> Vec<Sample> {
    (1..=6)
        .map(|t_ns| Sample {
            t_ns,
            value: t_ns as f64,
        })
        .filter(|sample| (3..=4).contains(&sample.t_ns))
        .collect()
}

#[test]
fn both_layouts_scan_to_the_filtered_input() {
    for layout in [SPARSE, OVERLAPPING] {
        let image = image(layout);
        let view = IndexedSegmentView::open(&image).expect("view");
        let rows = view.scan_series(SeriesId(1), 3, 4).expect("scan");
        let rows: Result<Vec<_>, _> = rows.collect();
        assert_eq!(rows.expect("rows"), expected(), "{layout:?}");
    }
}

/// Pruning: the blocks the directory selects for the query.
fn prune<'v>(view: &'v SegmentView) -> Vec<&'v DirectoryEntry> {
    view.directory().select(SeriesId(1), 3, 4).collect()
}

/// Decoding: decode the selected blocks, keep the range and merge by time.
fn decode(image: &[u8], selected: &[&DirectoryEntry]) -> Vec<Sample> {
    let mut rows = Vec::new();
    for entry in selected {
        let block = &image[entry.offset as usize..][..entry.len as usize];
        let samples = decode_block(block).expect("block").samples;
        rows.extend(samples.into_iter().filter(|s| (3..=4).contains(&s.t_ns)));
    }
    rows.sort_by_key(|sample| sample.t_ns);
    rows
}

#[test]
fn profile_counts_only_the_selected_blocks() {
    for (layout, visited) in [(SPARSE, 1), (OVERLAPPING, 3)] {
        let image = image(layout);
        let view = SegmentView::open(&image).expect("view");
        let selected = prune(&view);
        assert_eq!(selected.len(), visited, "{layout:?}");
        assert_eq!(decode(&image, &selected), expected(), "{layout:?}");
    }
}

/// Aggregation: one window over the decoded rows.
fn summarize(rows: &[Sample]) -> Vec<WindowAggregate> {
    let times: Vec<_> = rows.iter().map(|sample| sample.t_ns).collect();
    let values: Vec<_> = rows.iter().map(|sample| sample.value).collect();
    aggregate(&times, &values, 10).expect("aggregate")
}

/// Minimum, median and maximum of the batch values.
fn spread(mut batches: Vec<u128>) -> (u128, u128, u128) {
    batches.sort_unstable();
    (
        batches[0],
        batches[batches.len() / 2],
        batches[batches.len() - 1],
    )
}

#[test]
fn spread_reports_the_sorted_minimum_median_and_maximum() {
    assert_eq!(spread(vec![5, 1, 9, 3, 7]), (1, 5, 9));
}

/// Spread of the mean nanoseconds of one call of `phase` over 100 batches,
/// after `ITERATIONS` warm-up calls.
fn spread_ns<T>(mut phase: impl FnMut() -> T) -> (u128, u128, u128) {
    for _ in 0..ITERATIONS {
        black_box(phase());
    }
    let calls = ITERATIONS / BATCHES;
    let batches = (0..BATCHES).map(|_| {
        let start = Instant::now();
        for _ in 0..calls {
            black_box(phase());
        }
        start.elapsed().as_nanos() / u128::from(calls)
    });
    spread(batches.collect())
}

#[test]
fn phase_timings_are_reported_per_layout() {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    for (name, layout) in [("sparse", SPARSE), ("overlapping", OVERLAPPING)] {
        let image = image(layout);
        // Opened before any timer starts, so setup is not part of a phase.
        let view = SegmentView::open(&image).expect("view");
        let selected = prune(&view);
        let rows = decode(&image, &selected);
        let summary = summarize(&rows);
        assert_eq!((summary[0].count, summary[0].sum), (2, 7.0), "{name}");
        let pruning = spread_ns(|| prune(black_box(&view)));
        let decoding = spread_ns(|| decode(black_box(&image), black_box(&selected)));
        let aggregation = spread_ns(|| summarize(black_box(&rows)));
        let [pruning, decoding, aggregation] =
            [pruning, decoding, aggregation].map(|(min, mid, max)| format!("{min}/{mid}/{max}"));
        println!(
            "{name}: target={}-{} profile={profile} samples=6 blocks=3 visited={} \
             bytes={} rows={} iterations={ITERATIONS} batches={BATCHES} \
             min/median/max_ns: pruning={pruning} decoding={decoding} \
             aggregation={aggregation}",
            std::env::consts::ARCH,
            std::env::consts::OS,
            selected.len(),
            image.len(),
            rows.len(),
        );
    }
}
