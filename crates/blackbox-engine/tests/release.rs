use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{LockedWal, Sample, SeriesId, WalAppender};
use std::{fs, path::Path};

mod common;

const SERIES: SeriesId = SeriesId(7);

// The archived version 1 log of `blackbox-wal/tests/walv1.rs`, copied as bytes.
#[rustfmt::skip]
const LOG: [u8; 68] = [
    0x42, 0x57, 0x41, 0x4c, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x78, 0x00, 0x67, 0x9b, 0x08, 0x00, 0x07, 0x00, 0x00, 0x00, 0x2a, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80,
    0xad, 0xae, 0xe3, 0x5c, 0x08, 0x00, 0x07, 0x00, 0x00, 0x00, 0x2b, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xf8, 0x3f,
];

#[test]
fn a_replayed_version_1_log_keeps_the_sample_bits() {
    let engine = Engine::new(Head::new(2, 8).replayed(&LOG).unwrap());
    // -0.0 and 1.5 as IEEE 754 bits: a float comparison would accept 0.0.
    assert_eq!(
        scan(&engine),
        [(42, 0x8000_0000_0000_0000), (43, 0x3ff8_0000_0000_0000)]
    );
}

fn scan(engine: &Engine) -> Vec<(i64, u64)> {
    let view = engine.snapshot().unwrap();
    let samples = view.scan(SERIES, i64::MIN, i64::MAX).unwrap();
    samples
        .iter()
        .map(|sample| (sample.t_ns, sample.value.to_bits()))
        .collect()
}

fn open(path: &Path) -> LockedWal {
    let mut options = fs::OpenOptions::new();
    let file = options.read(true).write(true).open(path);
    LockedWal::lock(file.unwrap()).unwrap()
}

#[test]
fn a_version_1_log_keeps_its_samples_through_seal_and_recovery() {
    let root = std::env::temp_dir().join(format!("blackbox-release-{}", std::process::id()));
    let segments = root.join("segments");
    fs::create_dir_all(&segments).unwrap();
    let log_path = root.join("samples.wal");
    fs::write(&log_path, LOG).unwrap();
    let segment_path = segments.join("g1.seg");
    let image = common::image(&[(7, &[(42, -0.0), (43, 1.5)])]);
    {
        let engine = Engine::new(Head::new(2, 8).replayed(&LOG).unwrap());
        let mut file = open(&log_path);
        let mut wal = WalAppender::open(&mut file).unwrap();
        engine
            .seal_file_checkpointed(&mut wal, &segment_path, image)
            .unwrap();
        let (t_ns, value) = (44, 2.5);
        let later = Sample { t_ns, value };
        engine.append(&mut wal, SERIES, later).unwrap();
    }

    let sealed = vec![(segment_path.clone(), fs::read(&segment_path).unwrap())];
    let mut file = open(&log_path);
    let engine = Engine::recover(Head::new(2, 8), sealed, &mut file).unwrap();
    let view = engine.snapshot().unwrap();
    let levels = view.levels().unwrap();
    let names: Vec<_> = levels
        .iter()
        .map(|segment| segment.sealed.path.file_name())
        .collect();
    // The rows alone would also match a replay of every log record.
    assert_eq!(names, [Some(std::ffi::OsStr::new("g1.seg"))]);
    // Replaying the sealed records into a head that lost the segment's last
    // timestamps would return five rows.
    assert_eq!(
        scan(&engine),
        [
            (42, 0x8000_0000_0000_0000),
            (43, 0x3ff8_0000_0000_0000),
            (44, 0x4004_0000_0000_0000),
        ]
    );
    drop(file);
    fs::remove_dir_all(&root).unwrap();
}
