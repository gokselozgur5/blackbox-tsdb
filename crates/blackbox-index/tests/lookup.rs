use blackbox_index::{TagIndex, TagPredicate};
use blackbox_wal::{ChannelKey, SeriesId};
use std::time::Instant;

const WARMUP: usize = 16;
const SAMPLES: usize = 200;

const SERIES: u32 = 100_000;
const SEED: u64 = 49;

fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn catalog() -> (TagIndex, Vec<(SeriesId, ChannelKey)>) {
    let mut rng = SEED;
    let mut rows = Vec::with_capacity(SERIES as usize);
    let mut index = TagIndex::new();
    for id in 0..SERIES {
        let bits = splitmix(&mut rng);
        let site = ["a", "b", "c", "d"][(bits % 4) as usize];
        let rack = format!("r{}", (bits >> 8) % 64);
        let device = format!("d{id}");
        let axis = ["x", "y", "z"][((bits >> 16) % 3) as usize];
        let channel = ChannelKey::new(
            "imu",
            &[
                ("axis", axis),
                ("device", &device),
                ("rack", &rack),
                ("site", site),
            ],
        )
        .unwrap();
        index.insert(SeriesId(id), &channel).unwrap();
        rows.push((SeriesId(id), channel));
    }
    (index, rows)
}

fn scan(rows: &[(SeriesId, ChannelKey)], preds: &[TagPredicate]) -> Vec<SeriesId> {
    rows.iter()
        .filter(|(_, ch)| {
            preds.iter().all(|pred| {
                ch.tags().iter().any(|(key, value)| match pred {
                    TagPredicate::Equal {
                        key: want_key,
                        value: want,
                    } => key == want_key && value == want,
                    TagPredicate::AnyOf {
                        key: want_key,
                        values,
                    } => key == want_key && values.iter().any(|want| want == value),
                })
            })
        })
        .map(|(id, _)| *id)
        .collect()
}

#[test]
fn seeded_catalog_indexes_one_hundred_thousand_series() {
    let (index, rows) = catalog();
    assert_eq!(rows.len(), SERIES as usize);
    assert_eq!(index.select(&[]).len(), SERIES as usize);
}

#[test]
fn mixed_cardinality_lookup_matches_a_full_scan() {
    let (index, rows) = catalog();
    let low = [TagPredicate::Equal {
        key: "site".into(),
        value: "a".into(),
    }];
    let medium = [TagPredicate::Equal {
        key: "rack".into(),
        value: "r0".into(),
    }];
    let high = [TagPredicate::Equal {
        key: "device".into(),
        value: "d123".into(),
    }];
    let mixed = [
        TagPredicate::AnyOf {
            key: "axis".into(),
            values: vec!["x".into(), "y".into()],
        },
        TagPredicate::Equal {
            key: "site".into(),
            value: "a".into(),
        },
    ];
    assert_eq!(index.select(&low), scan(&rows, &low));
    assert_eq!(index.select(&medium), scan(&rows, &medium));
    assert_eq!(index.select(&high), scan(&rows, &high));
    assert_eq!(index.select(&mixed), scan(&rows, &mixed));
}

fn percentile(sorted: &[u128], pct: usize) -> u128 {
    sorted[(sorted.len() - 1) * pct / 100]
}

fn measure(index: &TagIndex, preds: &[TagPredicate]) -> [u128; 5] {
    for _ in 0..WARMUP {
        let _ = index.select(preds);
    }
    let mut samples: Vec<u128> = (0..SAMPLES)
        .map(|_| {
            let started = Instant::now();
            let _ = index.select(preds);
            started.elapsed().as_nanos()
        })
        .collect();
    samples.sort_unstable();
    [
        samples[0],
        percentile(&samples, 50),
        percentile(&samples, 90),
        percentile(&samples, 99),
        samples[SAMPLES - 1],
    ]
}

#[test]
fn records_mixed_cardinality_latency_distributions() {
    let (index, _) = catalog();
    let compiler = std::process::Command::new(option_env!("RUSTC").unwrap_or("rustc"))
        .arg("--version")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_else(|| "unavailable".to_owned());
    let cases: [(&str, Vec<TagPredicate>); 4] = [
        (
            "low",
            vec![TagPredicate::Equal {
                key: "site".into(),
                value: "a".into(),
            }],
        ),
        (
            "medium",
            vec![TagPredicate::Equal {
                key: "rack".into(),
                value: "r0".into(),
            }],
        ),
        (
            "high",
            vec![TagPredicate::Equal {
                key: "device".into(),
                value: "d123".into(),
            }],
        ),
        (
            "mixed",
            vec![
                TagPredicate::AnyOf {
                    key: "axis".into(),
                    values: vec!["x".into(), "y".into()],
                },
                TagPredicate::Equal {
                    key: "site".into(),
                    value: "a".into(),
                },
            ],
        ),
    ];
    println!("compiler={compiler}");
    println!(
        "target={}-{} warmup={WARMUP} samples={SAMPLES} series={SERIES} seed={SEED}",
        std::env::consts::ARCH,
        std::env::consts::OS
    );
    println!("workload=mixed-cardinality site=4 rack=64 device=unique axis=3");
    for (name, preds) in cases {
        let [min, p50, p90, p99, max] = measure(&index, &preds);
        println!("{name} min={min} p50={p50} p90={p90} p99={p99} max={max} ns");
        assert!(min <= p50 && p50 <= p90 && p90 <= p99 && p99 <= max);
    }
}

#[test]
fn submillisecond_lookup_matches_a_full_scan() {
    let (index, rows) = catalog();
    let cases: [&[TagPredicate]; 4] = [
        &[TagPredicate::Equal {
            key: "site".into(),
            value: "a".into(),
        }],
        &[TagPredicate::Equal {
            key: "rack".into(),
            value: "r0".into(),
        }],
        &[TagPredicate::Equal {
            key: "device".into(),
            value: "d123".into(),
        }],
        &[
            TagPredicate::AnyOf {
                key: "axis".into(),
                values: vec!["x".into(), "y".into()],
            },
            TagPredicate::Equal {
                key: "site".into(),
                value: "a".into(),
            },
        ],
    ];
    for preds in cases {
        let expected = scan(&rows, preds);
        for _ in 0..SAMPLES {
            assert_eq!(index.select(preds), expected);
        }
        let [_, _, _, p99, _] = measure(&index, preds);
        println!("p99={p99} ns hits={}", expected.len());
        if !cfg!(debug_assertions) {
            assert!(p99 < 1_000_000, "p99 {p99} ns exceeds 1 ms");
        }
    }
}
