use blackbox_index::{PostingList, TagDictionary, TagIndex};
use blackbox_wal::{ChannelKey, SeriesId};
use std::collections::BTreeMap;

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

fn dictionary_bytes(family: fn(u32) -> ChannelKey) -> usize {
    let mut dictionary = TagDictionary::default();
    for id in 0..SERIES {
        dictionary.intern_tags(&family(id)).unwrap();
    }
    dictionary.encode().unwrap().len()
}

fn posting_lists(family: fn(u32) -> ChannelKey) -> usize {
    let mut postings: BTreeMap<(String, String), PostingList> = BTreeMap::new();
    for id in 0..SERIES {
        for (key, value) in family(id).tags() {
            postings
                .entry((key.clone(), value.clone()))
                .or_insert_with(PostingList::new)
                .insert(SeriesId(id));
        }
    }
    postings.len()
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
    assert!(dictionary_bytes(high_channel) > dictionary_bytes(low_channel));
    assert_eq!(posting_lists(low_channel), 2);
    assert_eq!(posting_lists(high_channel), SERIES as usize);
    report_header();
}
