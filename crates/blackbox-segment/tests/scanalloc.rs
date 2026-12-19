#![cfg(not(debug_assertions))]

use std::hint::black_box;

#[test]
fn allocation_counter_detects_a_heap_allocation() {
    let value = black_box(42_u64);
    let allocations = allocation_counter::measure(|| {
        let boxed = Box::new(value);
        black_box(&boxed);
    });
    assert_eq!(allocations.count_total, 1);
    assert_eq!(allocations.bytes_total, 8);
}
