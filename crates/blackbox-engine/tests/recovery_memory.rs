//! Memory that reopening needs beyond the supplied images.
//!
//! Keep this the only test of the binary, so that no other test moves the peak.

use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::WalHeader;
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

mod common;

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
    let pair = |n| ((index * 10_000 + n) * 100_000, 1.0);
    let pairs: Vec<_> = (0..10_000).map(pair).collect();
    common::image(&[(1, &pairs)])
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
