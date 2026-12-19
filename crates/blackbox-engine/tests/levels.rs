use blackbox_engine::{
    compaction::plan_compaction, levels::LevelSegment, retention::SealedSegment,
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
