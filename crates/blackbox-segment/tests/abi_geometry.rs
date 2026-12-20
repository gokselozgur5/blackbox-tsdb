use blackbox_segment::directory::ENTRY_LEN;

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
