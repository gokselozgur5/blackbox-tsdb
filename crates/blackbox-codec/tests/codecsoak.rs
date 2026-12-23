//! Soak tests for mixed timestamp and binary64 blocks under damage.
//!
//! Every block is generated from a fixed seed, so a failing corpus entry can
//! be regenerated from its block index and replayed deterministically.

use blackbox_codec::{
    DeltaDecoder, DeltaEncoder, UndeltaError, UnwindowError, XorDecoder, XorEncoder,
};

/// Number of generated blocks per test.
const BLOCKS: u64 = 24;
/// Samples per block.
const SAMPLES: usize = 40;
/// Number of trailing bytes that receive truncation or mutation.
const TAIL_BYTES: usize = 16;
/// XOR masks applied to each damaged tail byte.
const MASKS: [u8; 4] = [0x01, 0x10, 0x80, 0xff];
/// Binary64 patterns that are always injected into value streams.
const EDGE_BITS: [u64; 8] = [
    0,
    0x8000_0000_0000_0000,
    1,
    0x7ff0_0000_0000_0000,
    0x7ff8_0000_0000_0001,
    0x000f_ffff_ffff_ffff,
    0x3ff0_0000_0000_0000,
    0xc000_0000_0000_0000,
];

/// A splitmix64 generator with a fixed seed per block.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}
