use blackbox_wal::crc32c;

#[test]
fn crc32c_matches_castagnoli_check_value() {
    assert_eq!(crc32c(b"123456789"), 0xe306_9283);
}
