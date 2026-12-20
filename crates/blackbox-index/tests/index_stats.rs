use blackbox_index::{TagDictionary, TagIndex};
use blackbox_wal::{ChannelKey, SeriesId};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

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

struct CountAlloc;

static LIVE: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let next = unsafe { System.realloc(ptr, layout, new_size) };
        if !next.is_null() {
            LIVE.fetch_add(new_size, Ordering::Relaxed);
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        next
    }
}

#[global_allocator]
static ALLOC: CountAlloc = CountAlloc;

fn live_bytes() -> usize {
    LIVE.load(Ordering::Relaxed)
}

fn dictionary_for(family: fn(u32) -> ChannelKey) -> TagDictionary {
    let mut dictionary = TagDictionary::default();
    for id in 0..SERIES {
        dictionary.intern_tags(&family(id)).unwrap();
    }
    dictionary
}

fn heap_bytes(family: fn(u32) -> ChannelKey) -> usize {
    let before = live_bytes();
    let index = fill(family);
    let used = live_bytes().saturating_sub(before);
    drop(index);
    used
}

#[test]
fn counting_allocator_tracks_a_heap_buffer() {
    let before = live_bytes();
    let buf = vec![0_u8; 4096];
    assert!(live_bytes() >= before + buf.len());
    drop(buf);
    let low = fill(low_channel);
    let high = fill(high_channel);
    assert_eq!(low.select(&[]).len(), SERIES as usize);
    assert_eq!(high.select(&[]).len(), SERIES as usize);
}

#[test]
fn measures_memory_per_series_for_low_and_high_cardinality() {
    let low = heap_bytes(low_channel);
    let high = heap_bytes(high_channel);
    let low_per = low / SERIES as usize;
    let high_per = high / SERIES as usize;
    assert!(low > 0);
    assert!(high > 0);
    assert!(high_per > low_per);
    let low_dict = dictionary_for(low_channel).encode().unwrap();
    let high_dict = dictionary_for(high_channel).encode().unwrap();
    assert!(high_dict.len() > low_dict.len());
    assert!(low_dict.starts_with(b"BTD1"));
}
