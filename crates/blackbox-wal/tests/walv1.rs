use blackbox_wal::{WalHeader, WAL_HEADER_LEN};

// Independently archived WAL v1 header. Little-endian, not produced by the crate.
const HEADER: [u8; WAL_HEADER_LEN] = [
    0x42, 0x57, 0x41, 0x4c, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

fn first_failing_offset(actual: &[u8], expected: &[u8]) -> Option<usize> {
    let shared = actual.len().min(expected.len());
    for offset in 0..shared {
        if actual[offset] != expected[offset] {
            return Some(offset);
        }
    }
    (actual.len() != expected.len()).then_some(shared)
}

fn assert_bytes(label: &str, actual: &[u8], expected: &[u8]) {
    if let Some(offset) = first_failing_offset(actual, expected) {
        panic!(
            "{label}: first failing input at byte {offset}: actual {:?} expected {:?}",
            actual.get(offset),
            expected.get(offset),
        );
    }
}

#[test]
fn serialized_header_matches_archived_fixture() {
    assert_eq!(&HEADER[..4], b"BWAL");
    assert_eq!(u16::from_le_bytes([HEADER[4], HEADER[5]]), 1);
    assert_eq!(u16::from_le_bytes([HEADER[6], HEADER[7]]), 0);
    assert_eq!(i64::from_le_bytes(HEADER[8..].try_into().unwrap()), 0);

    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    assert_bytes("header", &header.encode(), &HEADER);
    assert_eq!(WalHeader::decode(&HEADER), Ok(header));
}
