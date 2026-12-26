//! Memory that reopening needs beyond the supplied images.
//!
//! Keep this the only test of the binary, so that no other test moves the peak.

use blackbox_engine::{engine::Engine, head::Head};
use blackbox_segment::{blocks, directory::DirectoryEntry};
use blackbox_wal::{crc32c, WalHeader};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

/// The system allocator, counting the live bytes and their highest value.
struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), SeqCst) + layout.size();
        PEAK.fetch_max(live, SeqCst);
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), SeqCst);
        System.dealloc(pointer, layout);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// A segment image of 10,000 samples of series 1, 100 microseconds apart.
fn image(index: i64) -> Vec<u8> {
    let series_id = blocks::SeriesId(1);
    let sample = |n| blocks::Sample {
        t_ns: (index * 10_000 + n) * 100_000,
        value: 1.0,
    };
    let samples: Vec<_> = (0..10_000).map(sample).collect();
    let (min_t_ns, max_t_ns) = (samples[0].t_ns, samples[9_999].t_ns);
    let block = blocks::encode_block(series_id, &samples).unwrap();
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([min_t_ns.to_le_bytes(), max_t_ns.to_le_bytes()].concat());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(crc32c(&bytes).to_le_bytes());
    let entry = DirectoryEntry {
        series_id,
        sample_count: 10_000,
        min_t_ns,
        max_t_ns,
        offset: bytes.len() as u32,
        len: block.len() as u32,
    };
    bytes.extend(block);
    let start = bytes.len() as u64;
    bytes.extend(entry.to_bytes());
    bytes.extend(start.to_le_bytes());
    bytes.extend(crc32c(&entry.to_bytes()).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

#[test]
fn reopen_does_not_hold_the_samples_of_every_image() {
    let images: Vec<_> = (0..200).map(image).collect();
    let (flags, created_ns) = (0, 0);
    let wal = WalHeader { flags, created_ns }.encode();
    let head = Head::new(2, 8);
    let before = LIVE.load(SeqCst);
    PEAK.store(before, SeqCst);
    let engine = Engine::reopen(head, images, &wal);
    let above = PEAK.load(SeqCst) - before;
    assert!(engine.is_ok());
    assert!(above < 1 << 20, "peak above the images: {above} bytes");
}
