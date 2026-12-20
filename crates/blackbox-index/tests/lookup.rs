use blackbox_index::TagIndex;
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

#[test]
fn seeded_catalog_indexes_one_hundred_thousand_series() {
    let (index, rows) = catalog();
    assert_eq!(rows.len(), SERIES as usize);
    assert_eq!(index.select(&[]).len(), SERIES as usize);
}
