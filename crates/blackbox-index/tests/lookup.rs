use blackbox_index::{TagIndex, TagPredicate};
use blackbox_wal::{ChannelKey, SeriesId};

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
