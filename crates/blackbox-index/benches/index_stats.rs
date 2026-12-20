use blackbox_index::{PostingList, TagDictionary, TagIndex};
use blackbox_wal::{ChannelKey, SeriesId};
use std::collections::BTreeMap;
use std::time::Instant;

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

#[test]
fn measures_index_size_by_dictionary_and_posting_representation() {
    let setup_started = Instant::now();
    let low = fill(low_channel);
    let high = fill(high_channel);
    assert_eq!(low.select(&[]).len(), SERIES as usize);
    assert_eq!(high.select(&[]).len(), SERIES as usize);
    let setup = setup_started.elapsed();
    let measure_started = Instant::now();
    let low_dict = dictionary_bytes(low_channel);
    let high_dict = dictionary_bytes(high_channel);
    let low_posts = posting_lists(low_channel);
    let high_posts = posting_lists(high_channel);
    let measure = measure_started.elapsed();
    report_header();
    println!("workload_series: {SERIES}");
    println!("sample_distribution: low=axis:x|y high=device:d0..d63");
    println!("setup_ns: {}", setup.as_nanos());
    println!("measure_ns: {}", measure.as_nanos());
    println!("low_dictionary_bytes: {low_dict}");
    println!("high_dictionary_bytes: {high_dict}");
    println!("low_posting_lists: {low_posts}");
    println!("high_posting_lists: {high_posts}");
    println!("sparse_identifier_bytes: 2");
    assert!(high_dict > low_dict);
    assert_eq!(low_posts, 2);
    assert_eq!(high_posts, SERIES as usize);
}
