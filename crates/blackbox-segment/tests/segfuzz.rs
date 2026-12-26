//! Seeded mutations of segment offsets and block bit lengths with fresh checksums.

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

#[test]
fn checksum_matches_the_castagnoli_vector() {
    assert_eq!(checksum(b"123456789"), 0xe306_9283);
}
