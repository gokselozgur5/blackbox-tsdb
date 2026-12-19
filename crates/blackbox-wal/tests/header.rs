use blackbox_wal::{crc32c, WalHeader, WAL_HEADER_LEN};

const BASELINE: [u8; WAL_HEADER_LEN] = *b"BWAL\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";

#[test]
fn crc32c_matches_castagnoli_check_value() {
    assert_eq!(crc32c(b"123456789"), 0xe306_9283);
}

#[test]
fn header_matches_baseline_bytes() {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    assert_eq!(header.encode(), BASELINE);
    assert_eq!(WalHeader::decode(&BASELINE), Ok(header));
}

#[test]
fn header_preserves_flags_and_negative_timestamp_before_frame_bytes() {
    let header = WalHeader {
        flags: 0x1234,
        created_ns: -1,
    };
    let mut bytes = header.encode().to_vec();
    assert_eq!(&bytes[6..8], &[0x34, 0x12]);
    assert_eq!(&bytes[8..], &[0xff; 8]);
    bytes.extend_from_slice(&[0; 18]);
    assert_eq!(WalHeader::decode(&bytes), Ok(header));
}
