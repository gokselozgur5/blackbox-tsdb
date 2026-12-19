use blackbox_engine::retention::{plan_retention, RetentionError, RetentionPolicy, SealedSegment};
use std::path::Path;

fn sealed(path: &str, max_t_ns: i64, size_bytes: u64) -> SealedSegment<'_> {
    SealedSegment {
        path: Path::new(path),
        max_t_ns,
        size_bytes,
    }
}

#[test]
fn plans_independent_and_combined_limits() {
    let oldest = sealed("oldest.seg", 10, 4);
    let middle = sealed("middle.seg", 20, 6);
    let newest = sealed("newest.seg", 30, 8);
    let inventory = [newest, oldest, middle];

    for (max_age_ns, max_bytes, evict, retained_bytes) in [
        (None, None, vec![], 18),
        (Some(10), None, vec![oldest], 14),
        (None, Some(8), vec![oldest, middle], 8),
        (Some(10), Some(8), vec![oldest, middle], 8),
        (Some(10), Some(18), vec![oldest], 14),
    ] {
        let policy = RetentionPolicy {
            max_age_ns,
            max_bytes,
        };
        let plan = plan_retention(&inventory, policy, 30).unwrap();
        assert_eq!(plan.evict, evict, "{policy:?}");
        assert_eq!(plan.retained_bytes, retained_bytes, "{policy:?}");
    }
}

#[test]
fn equal_ages_use_path_order_at_an_exact_byte_boundary() {
    let first = sealed("a.seg", 10, u64::MAX - 1);
    let second = sealed("b.seg", 10, 1);
    let policy = RetentionPolicy {
        max_age_ns: Some(0),
        max_bytes: Some(1),
    };
    for inventory in [[first, second], [second, first]] {
        let plan = plan_retention(&inventory, policy, 10).unwrap();
        assert_eq!(plan.evict, [first]);
        assert_eq!(plan.retained_bytes, 1);
    }
}

#[test]
fn handles_full_timestamp_range_and_future_segments() {
    let earliest = sealed("earliest.seg", i64::MIN, 1);
    let latest = sealed("latest.seg", i64::MAX, 2);
    for watermark in [i64::MIN, i64::MAX] {
        let policy = RetentionPolicy {
            max_age_ns: Some(u64::MAX),
            max_bytes: None,
        };
        let plan = plan_retention(&[earliest, latest], policy, watermark).unwrap();
        assert!(plan.evict.is_empty());
        assert_eq!(plan.retained_bytes, 3);
    }
}

#[test]
fn checks_byte_totals_after_age_eviction() {
    let oldest = sealed("oldest.seg", 0, u64::MAX);
    let newest = sealed("newest.seg", 1, 1);
    let inventory = [oldest, newest];
    assert_eq!(
        plan_retention(&inventory, RetentionPolicy::default(), 1),
        Err(RetentionError::SizeOverflow)
    );

    let policy = RetentionPolicy {
        max_age_ns: Some(0),
        max_bytes: Some(0),
    };
    let plan = plan_retention(&inventory, policy, 1).unwrap();
    assert_eq!(plan.evict, inventory);
    assert_eq!(plan.retained_bytes, 0);
}

#[test]
fn rejects_duplicate_inventory_paths() {
    let first = sealed("same.seg", 0, 1);
    let second = sealed("same.seg", 1, 2);
    assert_eq!(
        plan_retention(&[first, second], RetentionPolicy::default(), 1),
        Err(RetentionError::DuplicatePath)
    );
}
