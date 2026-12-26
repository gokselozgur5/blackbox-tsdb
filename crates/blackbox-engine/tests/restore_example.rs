#[path = "../examples/restore_example.rs"]
#[allow(dead_code)]
mod example;

use example::{back_up, contents, record, restore, Scratch};

// Two samples share a timestamp, and the first one is a negative zero.
const EXPECTED: [(i64, f64); 3] = [(1, -0.0), (2, 1.0), (2, 4.0)];

#[test]
fn restored_copy_keeps_every_sample_bit_for_bit() {
    let (original, copy) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    record(&original.0).unwrap();
    back_up(&original.0, &copy.0).unwrap();
    let restored = restore(&copy.0).unwrap();
    let bits: Vec<_> = restored
        .iter()
        .map(|sample| (sample.t_ns, sample.value.to_bits()))
        .collect();
    assert_eq!(bits, EXPECTED.map(|(t_ns, value)| (t_ns, value.to_bits())));
}

#[test]
fn backup_and_restore_leave_the_original_untouched() {
    let (original, copy) = (Scratch::new().unwrap(), Scratch::new().unwrap());
    record(&original.0).unwrap();
    let before = contents(&original.0).unwrap();
    let names: Vec<_> = before.iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["head.wal", "series.seg"]);
    back_up(&original.0, &copy.0).unwrap();
    restore(&copy.0).unwrap();
    assert_eq!(contents(&original.0).unwrap(), before);
}

#[test]
fn concurrent_scratch_directories_do_not_collide() {
    let threads: Vec<_> = (0..8)
        .map(|_| {
            std::thread::spawn(|| {
                (0..100)
                    .map(|_| Scratch::new().map_err(|error| error.to_string()))
                    .collect::<Result<Vec<_>, _>>()
            })
        })
        .collect();
    let made: Vec<_> = threads
        .into_iter()
        .flat_map(|thread| thread.join().unwrap().unwrap())
        .collect();
    assert_eq!(made.len(), 800);
}
