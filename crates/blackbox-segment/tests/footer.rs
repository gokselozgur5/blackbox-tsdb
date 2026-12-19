// Use the normal polynomial and reverse each input byte for CRC-32C.
fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte.reverse_bits()) << 24;
        for _ in 0..8 {
            let high_bit = crc & (1 << 31);
            crc <<= 1;
            if high_bit != 0 {
                crc ^= 0x1edc_6f41;
            }
        }
    }
    !crc.reverse_bits()
}

#[test]
fn independent_checksum_matches_the_castagnoli_check_value() {
    assert_eq!(checksum(b"123456789"), 0xe306_9283);
}
