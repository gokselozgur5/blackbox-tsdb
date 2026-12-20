use blackbox_index::{PostingList, TagDictionary, TagIndex};
use blackbox_wal::{ChannelKey, SeriesId};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "blackbox-index-stats-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const BITMAP_WORDS: usize = (u16::MAX as usize + 1) / u64::BITS as usize;
const SPARSE_LIMIT: usize = BITMAP_WORDS * std::mem::size_of::<u64>() / std::mem::size_of::<u16>();

const SERIES: u32 = 64;

fn low_channel(id: u32) -> ChannelKey {
    let axis = if id.is_multiple_of(2) { "x" } else { "y" };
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

fn postings_for(family: fn(u32) -> ChannelKey) -> BTreeMap<(String, String), PostingList> {
    let mut postings: BTreeMap<(String, String), PostingList> = BTreeMap::new();
    for id in 0..SERIES {
        for (key, value) in family(id).tags() {
            postings
                .entry((key.clone(), value.clone()))
                .or_default()
                .insert(SeriesId(id));
        }
    }
    postings
}

fn encode_postings(postings: &BTreeMap<(String, String), PostingList>) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(postings.len() as u32).to_le_bytes());
    for list in postings.values() {
        let ids: Vec<u32> = list.iter().map(|id| id.0).collect();
        bytes.extend_from_slice(&(ids.len() as u32).to_le_bytes());
        for id in ids {
            bytes.extend_from_slice(&id.to_le_bytes());
        }
    }
    bytes
}

fn posting_payload(list: &PostingList) -> (usize, usize, usize) {
    let mut buckets: BTreeMap<u16, usize> = BTreeMap::new();
    for id in list.iter() {
        *buckets.entry((id.0 >> 16) as u16).or_default() += 1;
    }
    let mut sparse = 0;
    let mut dense = 0;
    let mut sparse_ids = 0;
    for count in buckets.values().copied() {
        if count <= SPARSE_LIMIT {
            sparse += count * std::mem::size_of::<u16>();
            sparse_ids += count;
        } else {
            dense += BITMAP_WORDS * std::mem::size_of::<u64>();
        }
    }
    (sparse, dense, sparse_ids)
}

fn dictionary_for(family: fn(u32) -> ChannelKey) -> TagDictionary {
    let mut dictionary = TagDictionary::default();
    for id in 0..SERIES {
        dictionary.intern_tags(&family(id)).unwrap();
    }
    dictionary
}

fn family_bytes(family: fn(u32) -> ChannelKey) -> usize {
    let dict = dictionary_for(family).encode().unwrap().len();
    let postings = postings_for(family)
        .values()
        .map(|list| {
            let (sparse, dense, _) = posting_payload(list);
            sparse + dense
        })
        .sum::<usize>();
    dict + postings
}

#[test]
fn fills_low_and_high_cardinality_families() {
    let low = fill(low_channel);
    let high = fill(high_channel);
    assert_eq!(low.select(&[]).len(), SERIES as usize);
    assert_eq!(high.select(&[]).len(), SERIES as usize);
}

#[test]
fn measures_memory_per_series_for_low_and_high_cardinality() {
    let low = family_bytes(low_channel);
    let high = family_bytes(high_channel);
    let low_per = low / SERIES as usize;
    let high_per = high / SERIES as usize;
    assert!(low > 0);
    assert!(high > 0);
    assert!(high_per > low_per);
    let low_dict = dictionary_for(low_channel).encode().unwrap();
    let high_dict = dictionary_for(high_channel).encode().unwrap();
    assert!(high_dict.len() > low_dict.len());
    assert!(low_dict.starts_with(b"BTD1"));
    assert_eq!(postings_for(low_channel).len(), 2);
    assert_eq!(postings_for(high_channel).len(), SERIES as usize);
    assert_eq!(SPARSE_LIMIT, 4096);
    assert_eq!(BITMAP_WORDS, 1024);
    let (sparse, dense, sparse_ids) =
        posting_payload(&postings_for(high_channel)[&("device".into(), "d0".into())]);
    assert_eq!((sparse, dense, sparse_ids), (2, 0, 1));
    let fixture = Fixture::new();
    let dict_path = fixture.0.join("dictionary");
    dictionary_for(low_channel).save(&dict_path).unwrap();
    let encoded = dictionary_for(low_channel).encode().unwrap();
    assert_eq!(fs::read(&dict_path).unwrap(), encoded);
    assert_eq!(
        fs::metadata(&dict_path).unwrap().len() as usize,
        encoded.len()
    );
}

#[test]
fn reconciles_encoded_sizes_and_reports_sparse_identifier_cost() {
    let fixture = Fixture::new();
    let postings = postings_for(high_channel);
    let image = encode_postings(&postings);
    let path = fixture.0.join("postings");
    fs::write(&path, &image).unwrap();
    let loaded = fs::read(&path).unwrap();
    assert_eq!(loaded, image);
    assert_eq!(fs::metadata(&path).unwrap().len() as usize, image.len());
    let mut sparse = 0;
    let mut sparse_ids = 0;
    for list in postings.values() {
        let (s, d, ids) = posting_payload(list);
        assert_eq!(d, 0);
        sparse += s;
        sparse_ids += ids;
    }
    assert_eq!(sparse_ids, SERIES as usize);
    assert_eq!(sparse, sparse_ids * 2);
    assert!(sparse / sparse_ids > 0);
    let mut dense_list = PostingList::new();
    for id in 0..5000 {
        dense_list.insert(SeriesId(id));
    }
    let (dense_sparse, dense_bytes, dense_sparse_ids) = posting_payload(&dense_list);
    assert_eq!((dense_sparse, dense_bytes, dense_sparse_ids), (0, 8192, 0));
    assert!(sparse / sparse_ids > dense_bytes / 5000);
}
