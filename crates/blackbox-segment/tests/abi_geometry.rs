use blackbox_segment::{
    blocks::SeriesId,
    directory::{BlockDirectory, DirectoryEntry, DirectoryError, ENTRY_LEN},
    footer::{SegmentError, SegmentFooter},
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const IMAGE: &[u8] = include_bytes!("fixtures/segv1-padded.bin");

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let path = std::env::temp_dir().join(format!(
            "blackbox-abi-geometry-{}-{}-{sequence}",
            std::process::id(),
            nonce.as_nanos()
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

fn independent_entry(
    series_id: u32,
    sample_count: u32,
    min_t_ns: i64,
    max_t_ns: i64,
    offset: u32,
    len: u32,
) -> [u8; ENTRY_LEN] {
    let mut bytes = [0; ENTRY_LEN];
    bytes[0..4].copy_from_slice(&series_id.to_le_bytes());
    bytes[4..8].copy_from_slice(&sample_count.to_le_bytes());
    bytes[8..16].copy_from_slice(&min_t_ns.to_le_bytes());
    bytes[16..24].copy_from_slice(&max_t_ns.to_le_bytes());
    bytes[24..28].copy_from_slice(&offset.to_le_bytes());
    bytes[28..32].copy_from_slice(&len.to_le_bytes());
    bytes
}

fn first_mismatch(actual: &[u8], expected: &[u8]) -> Option<usize> {
    actual
        .iter()
        .zip(expected)
        .position(|(left, right)| left != right)
        .or_else(|| (actual.len() != expected.len()).then_some(actual.len().min(expected.len())))
}

fn assert_same_bytes(label: &str, actual: &[u8], expected: &[u8]) {
    if let Some(offset) = first_mismatch(actual, expected) {
        panic!(
            "{label}: first failing input at offset {offset}: actual {:02x?} expected {:02x?}",
            actual.get(offset),
            expected.get(offset)
        );
    }
}

#[test]
fn independent_layout_places_offset_and_length_in_the_last_eight_bytes() {
    assert_eq!(ENTRY_LEN, 32);
    let bytes = independent_entry(1, 1, 0, 0, 32, 8);
    assert_same_bytes("offset field", &bytes[24..28], &32u32.to_le_bytes());
    assert_same_bytes("length field", &bytes[28..32], &8u32.to_le_bytes());
}

#[test]
fn field_limit_descriptors_round_trip_against_independent_bytes() {
    let cases = [
        (0, 1, 0, 0, 32, 1),
        (u32::MAX, u32::MAX, i64::MIN, i64::MAX, u32::MAX - 1, 1),
        (1, u32::MAX, i64::MAX, i64::MAX, 32, u32::MAX),
    ];
    for (series, count, min_t, max_t, offset, len) in cases {
        let expected = independent_entry(series, count, min_t, max_t, offset, len);
        let decoded = DirectoryEntry::from_bytes(expected);
        assert_eq!(decoded.series_id, SeriesId(series));
        assert_eq!(decoded.sample_count, count);
        assert_eq!((decoded.min_t_ns, decoded.max_t_ns), (min_t, max_t));
        assert_eq!((decoded.offset, decoded.len), (offset, len));
        assert_same_bytes("limit entry", &decoded.to_bytes(), &expected);
    }
}

#[test]
fn near_limit_offsets_validate_without_a_multi_gigabyte_image() {
    let offset = u32::MAX - 1;
    let bytes = independent_entry(u32::MAX, u32::MAX, i64::MIN, i64::MAX, offset, 1);
    let directory = BlockDirectory::from_bytes(&bytes, offset..u32::MAX).unwrap();
    let entry = DirectoryEntry::from_bytes(bytes);
    assert_eq!(directory.entries(), &[entry]);
    assert_eq!(entry.offset.checked_add(entry.len), Some(u32::MAX));
}

#[test]
fn wrapping_extents_are_rejected_from_synthetic_descriptors() {
    let offset = u32::MAX;
    let bytes = independent_entry(1, 1, 0, 0, offset, 1);
    assert_eq!(offset.wrapping_add(1), 0);
    assert_eq!(
        BlockDirectory::from_bytes(&bytes, 32..u32::MAX),
        Err(DirectoryError::ExtentOverflow { offset })
    );
    let offset = u32::MAX - 3;
    let bytes = independent_entry(1, 1, 0, 0, offset, 8);
    assert_eq!(offset.wrapping_add(8), 4);
    assert_eq!(
        BlockDirectory::from_bytes(&bytes, 32..u32::MAX),
        Err(DirectoryError::ExtentOverflow { offset })
    );
}

#[test]
fn disposable_fixture_retains_the_original_segment_bytes() {
    let fixture = Fixture::new();
    let path = fixture.0.join("original.seg");
    fs::write(&path, IMAGE).unwrap();
    assert_same_bytes("original fixture", &fs::read(&path).unwrap(), IMAGE);
}

#[test]
fn mutated_fixture_rejects_a_wrapping_extent_and_keeps_the_original() {
    let fixture = Fixture::new();
    let path = fixture.0.join("original.seg");
    fs::write(&path, IMAGE).unwrap();
    let original = fs::read(&path).unwrap();
    let index = u64::from_le_bytes(
        original[original.len() - 16..original.len() - 8]
            .try_into()
            .unwrap(),
    ) as usize;
    let mut mutated = original.clone();
    mutated[index + 24..index + 28].copy_from_slice(&u32::MAX.to_le_bytes());
    let directory = &mutated[index..mutated.len() - 16];
    assert_eq!(
        BlockDirectory::from_bytes(directory, 32..index as u32),
        Err(DirectoryError::ExtentOverflow { offset: u32::MAX })
    );
    assert_same_bytes("retained original", &fs::read(&path).unwrap(), &original);
}

#[test]
fn narrowed_directory_offset_that_would_wrap_is_rejected() {
    let fixture = Fixture::new();
    let path = fixture.0.join("original.seg");
    fs::write(&path, IMAGE).unwrap();
    let original = fs::read(&path).unwrap();
    let footer = original.len() - 16;
    let index = u64::from_le_bytes(original[footer..footer + 8].try_into().unwrap());
    let wrapped = (1u64 << 32) + index;
    assert_eq!(wrapped as u32, index as u32);
    let mut mutated = original.clone();
    mutated[footer..footer + 8].copy_from_slice(&wrapped.to_le_bytes());
    assert_eq!(
        SegmentFooter::parse(&mutated).unwrap_err(),
        SegmentError::InvalidDirectoryOffset
    );
    assert_same_bytes("retained original", &fs::read(&path).unwrap(), &original);
}
