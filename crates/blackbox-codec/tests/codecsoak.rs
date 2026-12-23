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

/// The source samples of one block, which serve as the oracle.
#[derive(Debug, PartialEq)]
struct Block {
    timestamps: Vec<i64>,
    values: Vec<u64>,
}

/// Build block `index` with monotonic timestamps and mixed binary64 payloads.
fn block(index: u64) -> Block {
    let mut rng = Rng(index.wrapping_mul(0x1234_5678_9abc_def1) ^ 0x5eed);
    let mut timestamp = (rng.next() >> 2) as i64;
    let mut timestamps = Vec::with_capacity(SAMPLES);
    let mut values = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        timestamps.push(timestamp);
        timestamp += match rng.next() % 4 {
            0 => 0,
            1 => (rng.next() % 128) as i64,
            2 => (rng.next() % (1 << 20)) as i64,
            _ => (rng.next() % (1 << 40)) as i64,
        };
        values.push(match rng.next() % 3 {
            0 => EDGE_BITS[(rng.next() % EDGE_BITS.len() as u64) as usize],
            _ => rng.next(),
        });
    }
    Block { timestamps, values }
}

/// An encoded stream with the bit offset at the end of each record.
struct Stream {
    bytes: Vec<u8>,
    valid_bits: usize,
    ends: Vec<usize>,
}

fn encode(block: &Block) -> (Stream, Stream) {
    let mut timestamps = DeltaEncoder::default();
    let mut timestamp_ends = Vec::with_capacity(SAMPLES);
    for &timestamp in &block.timestamps {
        timestamps
            .push(timestamp)
            .expect("generated timestamps are monotonic");
        timestamp_ends.push(timestamps.bit_len());
    }
    let mut values = XorEncoder::default();
    let mut value_ends = Vec::with_capacity(SAMPLES);
    for &bits in &block.values {
        values.push(bits).expect("in-memory write");
        value_ends.push(values.bit_len());
    }
    let timestamp_bits = timestamps.bit_len();
    let value_bits = values.bit_len();
    (
        Stream {
            bytes: timestamps.finish(),
            valid_bits: timestamp_bits,
            ends: timestamp_ends,
        },
        Stream {
            bytes: values.finish(),
            valid_bits: value_bits,
            ends: value_ends,
        },
    )
}
