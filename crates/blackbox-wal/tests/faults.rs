// Independently archived WAL v1 bytes. Little-endian, not produced by the crate.
const HEADER: [u8; 16] = *b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0";
const FRAME_A: [u8; 26] = [
    0x78, 0x00, 0x67, 0x9b, 8, 0, 7, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
];
const FRAME_B: [u8; 26] = [
    0xad, 0xae, 0xe3, 0x5c, 8, 0, 7, 0, 0, 0, 43, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xf8, 0x3f,
];

struct MemoryWal {
    bytes: Vec<u8>,
    durable: Vec<u8>,
}

impl MemoryWal {
    fn new() -> Self {
        Self {
            bytes: HEADER.to_vec(),
            durable: HEADER.to_vec(),
        }
    }
}
