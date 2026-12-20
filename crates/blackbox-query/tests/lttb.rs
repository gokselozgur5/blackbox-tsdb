use blackbox_query::lttb::downsample;
use blackbox_segment::blocks::Sample;

fn sample(t_ns: i64, value: f64) -> Sample {
    Sample { t_ns, value }
}

fn area(ax: f64, ay: f64, bx: f64, by: f64, cx: f64, cy: f64) -> f64 {
    ((ax - cx) * (by - ay) - (ax - bx) * (cy - ay)).abs() * 0.5
}

fn bucket_avg(samples: &[Sample], start: usize, end: usize) -> (f64, f64) {
    let len = (end - start) as f64;
    let x = samples[start..end]
        .iter()
        .map(|s| s.t_ns as f64)
        .sum::<f64>()
        / len;
    let y = samples[start..end].iter().map(|s| s.value).sum::<f64>() / len;
    (x, y)
}

fn reference(samples: &[Sample], threshold: usize) -> Vec<Sample> {
    if samples.len() <= threshold {
        return samples.to_vec();
    }
    let every = (samples.len() - 2) as f64 / (threshold - 2) as f64;
    let mut out = vec![samples[0]];
    let mut selected = 0usize;
    for bucket in 0..threshold - 2 {
        let start = (bucket as f64 * every).floor() as usize + 1;
        let end = ((bucket + 1) as f64 * every).floor() as usize + 1;
        let mut avg_end = ((bucket + 2) as f64 * every).floor() as usize + 1;
        if avg_end > samples.len() {
            avg_end = samples.len();
        }
        let (avg_x, avg_y) = bucket_avg(samples, end, avg_end);
        let mut best = start;
        let mut best_area = -1.0;
        for (offset, point) in samples[start..end].iter().enumerate() {
            let triangle = area(
                samples[selected].t_ns as f64,
                samples[selected].value,
                point.t_ns as f64,
                point.value,
                avg_x,
                avg_y,
            );
            if triangle > best_area {
                best_area = triangle;
                best = start + offset;
            }
        }
        out.push(samples[best]);
        selected = best;
    }
    out.push(samples[samples.len() - 1]);
    out
}

#[test]
fn compares_interior_points_with_a_direct_reference_and_keeps_endpoints() {
    let samples = [
        sample(0, 1.0),
        sample(3, 4.0),
        sample(5, 2.0),
        sample(9, 8.0),
        sample(11, 3.0),
        sample(16, 7.0),
        sample(18, 0.0),
        sample(22, 5.0),
        sample(27, 6.0),
        sample(30, 2.0),
    ];
    let downsampled = downsample(&samples, 5).expect("downsample");
    assert_eq!(downsampled, reference(&samples, 5));
    assert_eq!(downsampled[0], samples[0]);
    assert_eq!(
        downsampled[downsampled.len() - 1],
        samples[samples.len() - 1]
    );
    assert_eq!(samples[0], sample(0, 1.0));
    assert_eq!(samples[9], sample(30, 2.0));
}

#[test]
fn covers_flat_traces_tied_areas_and_small_output_sizes() {
    let flat: Vec<_> = (0..8).map(|t| sample(t * 3, 4.0)).collect();
    let flat_out = downsample(&flat, 4).expect("flat");
    assert_eq!(flat_out, reference(&flat, 4));
    assert_eq!(flat_out[0], flat[0]);
    assert_eq!(flat_out[flat_out.len() - 1], flat[flat.len() - 1]);

    let tied = [
        sample(0, 0.0),
        sample(4, 2.0),
        sample(6, 2.0),
        sample(7, 0.0),
        sample(8, 0.0),
        sample(10, 0.0),
    ];
    let tied_out = downsample(&tied, 3).expect("tied");
    assert_eq!(tied_out, reference(&tied, 3));
    assert_eq!(tied_out, [tied[0], tied[1], tied[5]]);

    let trace = [
        sample(0, 1.0),
        sample(2, 3.0),
        sample(4, 0.0),
        sample(6, 2.0),
    ];
    for threshold in [0, 1, 2] {
        assert_eq!(
            downsample(&trace, threshold),
            Err(blackbox_query::lttb::LttbError::ThresholdTooSmall {
                threshold,
                samples: 4
            })
        );
    }
    assert_eq!(downsample(&trace, 4).expect("keep"), trace);
    assert_eq!(trace[0], sample(0, 1.0));
}
