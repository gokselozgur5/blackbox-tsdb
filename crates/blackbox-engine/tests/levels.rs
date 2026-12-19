use blackbox_engine::{
    compaction::{plan_compaction, CompactionError},
    levels::LevelSegment,
    retention::SealedSegment,
};
use std::path::Path;

fn file(path: &str, level: u32, min: i64, max: i64, bytes: u64) -> LevelSegment<'_> {
    LevelSegment {
        sealed: SealedSegment {
            path: Path::new(path),
            max_t_ns: max,
            size_bytes: bytes,
        },
        level,
        min_t_ns: min,
        reserved: false,
    }
}

#[test]
fn plans_touching_and_contained_spans_in_stable_order() {
    let a = file("a", 0, 2, 2, 2);
    let b = file("b", 1, 2, 5, 3);
    let c = file("c", 0, 3, 4, 4);
    let d = file("d", 0, 5, 8, 5);
    let disjoint = file("disjoint", 1, 9, 10, 1);
    let distant_level = file("distant", 2, 2, 8, 100);

    let mut inventory = [disjoint, d, c, b, a, distant_level];
    let plan = plan_compaction(&inventory, 0, 14).unwrap().unwrap();
    assert_eq!(plan.destination_level, 1);
    assert_eq!(plan.inputs, [a, b, c, d]);
    assert_eq!(plan.total_bytes, 14);
    inventory.reverse();
    assert_eq!(plan_compaction(&inventory, 0, 14).unwrap(), Some(plan));
    assert_eq!(plan_compaction(&inventory, 0, 13).unwrap(), None);
}

#[test]
fn skips_reserved_and_over_budget_groups_as_units() {
    let source = file("source", 0, i64::MIN, -5, u64::MAX);
    let target = file("target", 1, -5, -4, 1);
    let later = file("later", 0, 0, i64::MAX, 1);
    let later_target = file("later-target", 1, i64::MAX, i64::MAX, 1);
    let inventory = [source, target, later, later_target];
    let plan = plan_compaction(&inventory, 0, u64::MAX).unwrap().unwrap();
    assert_eq!(plan.inputs, [later, later_target]);
    assert_eq!(plan_compaction(&inventory, 0, 0).unwrap(), None);

    let reserved = LevelSegment {
        reserved: true,
        ..target
    };
    let cheap_source = file("cheap", 0, -6, -5, 1);
    let extends_reserved = file("extends", 1, -4, -3, 1);
    let inventory = [
        cheap_source,
        reserved,
        extends_reserved,
        later,
        later_target,
    ];
    let plan = plan_compaction(&inventory, 0, 3).unwrap().unwrap();
    assert_eq!(plan.inputs, [later, later_target]);
    assert_eq!(plan_compaction(&inventory[..3], 0, 3).unwrap(), None);
}

#[test]
fn rejects_invalid_inventories() {
    let first = file("shared", 0, 0, 5, 1);
    let duplicate = file("shared", 1, 0, 5, 1);
    assert_eq!(
        plan_compaction(&[first, duplicate], 0, 2),
        Err(CompactionError::DuplicatePath(Path::new("shared")))
    );

    let reversed = file("reversed", 1, 6, 5, 1);
    assert_eq!(
        plan_compaction(&[first, reversed], 0, 2),
        Err(CompactionError::ReversedBounds(Path::new("reversed")))
    );
    assert_eq!(
        plan_compaction(&[], u32::MAX, 0),
        Err(CompactionError::NoAdjacentLevel)
    );
}

#[test]
fn requires_overlap_across_both_levels() {
    let first = file("first", 0, 0, 4, 1);
    let same_level = file("same", 0, 4, 6, 1);
    let disjoint = file("disjoint", 1, 7, 9, 1);
    assert_eq!(
        plan_compaction(&[first, same_level, disjoint], 0, 3).unwrap(),
        None
    );
    assert_eq!(plan_compaction(&[], 0, 0).unwrap(), None);
}
