use blackbox_index::TagIndex;
use blackbox_wal::{ChannelKey, SeriesId};

const SERIES: u32 = 64;

fn low_channel(id: u32) -> ChannelKey {
    let axis = if id % 2 == 0 { "x" } else { "y" };
    ChannelKey::new("imu", &[("axis", axis)]).unwrap()
}

fn high_channel(id: u32) -> ChannelKey {
    ChannelKey::new("imu", &[("device", &format!("d{id}"))]).unwrap()
}

fn fill(family: fn(u32) -> ChannelKey) -> TagIndex {
    let mut index = TagIndex::new();
    for id in 0..SERIES {
        index.insert(SeriesId(id), &family(id)).unwrap();
    }
    index
}

fn report_header() {
    let target = format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS);
    let build_flags = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    println!("target: {target}");
    println!("build_flags: {build_flags}");
}

#[test]
fn reports_target_and_build_flags() {
    assert_eq!(fill(low_channel).select(&[]).len(), SERIES as usize);
    assert_eq!(fill(high_channel).select(&[]).len(), SERIES as usize);
    report_header();
}
