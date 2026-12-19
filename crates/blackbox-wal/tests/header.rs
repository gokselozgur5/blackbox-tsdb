use blackbox_wal::{crc32c, StorageError, WalHeader, WAL_HEADER_LEN};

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

#[test]
fn header_rejects_every_truncated_prefix() {
    for len in 0..WAL_HEADER_LEN {
        assert_eq!(
            WalHeader::decode(&BASELINE[..len]),
            Err(StorageError::BoundsViolation {
                offset: 0,
                len: WAL_HEADER_LEN,
            }),
            "prefix length {len}",
        );
    }
}

#[test]
fn header_rejects_invalid_magic_and_unsupported_version() {
    let mut bytes = BASELINE;
    bytes[0] = b'X';
    assert_eq!(WalHeader::decode(&bytes), Err(StorageError::InvalidMagic));
    let mut bytes = BASELINE;
    bytes[4] = 2;
    assert_eq!(
        WalHeader::decode(&bytes),
        Err(StorageError::UnsupportedVersion(2)),
    );
}

#[test]
fn header_encodes_asymmetric_signed_timestamp_in_little_endian_order() {
    let header = WalHeader {
        flags: 0,
        created_ns: i64::MIN + 1,
    };
    let mut bytes = BASELINE;
    bytes[8..].copy_from_slice(&[0x01, 0, 0, 0, 0, 0, 0, 0x80]);
    assert_eq!(header.encode(), bytes);
    assert_eq!(WalHeader::decode(&bytes), Ok(header));
}
