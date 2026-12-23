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

/// Collect items until the logical end or the first error. Giving up after
/// `limit` calls keeps a damaged stream from stalling the test.
fn drain<T, E>(
    mut next: impl FnMut() -> Result<Option<T>, E>,
    limit: usize,
) -> Result<(Vec<T>, Option<E>), String> {
    let mut items = Vec::new();
    for _ in 0..limit {
        match next() {
            Ok(Some(item)) => items.push(item),
            Ok(None) => return Ok((items, None)),
            Err(error) => return Ok((items, Some(error))),
        }
    }
    Err(format!(
        "no terminal state after {limit} calls and {} items",
        items.len()
    ))
}

/// Decode timestamps. The error is `Some(true)` for a truncated record.
fn decode_timestamps(bytes: &[u8], valid_bits: usize) -> Result<(Vec<i64>, Option<bool>), String> {
    let mut decoder =
        DeltaDecoder::new(bytes, valid_bits).map_err(|error| format!("bounds: {error:?}"))?;
    let (items, error) = drain(|| decoder.next_timestamp(), valid_bits + 2)?;
    Ok((
        items,
        error.map(|error| matches!(error, UndeltaError::Read(_))),
    ))
}

/// Decode binary64 bits. The error is `Some(true)` for a truncated record.
fn decode_values(bytes: &[u8], valid_bits: usize) -> Result<(Vec<u64>, Option<bool>), String> {
    let mut decoder =
        XorDecoder::new(bytes, valid_bits).map_err(|error| format!("bounds: {error:?}"))?;
    let (items, error) = drain(|| decoder.next_bits(), valid_bits + 2)?;
    Ok((
        items,
        error.map(|error| matches!(error, UnwindowError::Read(_))),
    ))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Describe a failing entry so that it can be replayed from its block index.
fn replay(index: u64, label: &str, bytes: &[u8], valid_bits: usize, reason: String) -> String {
    format!(
        "replay block {index}, {label} stream, {valid_bits} valid bits, bytes {}: {reason}",
        hex(bytes)
    )
}

#[test]
fn seeded_generator_is_repeatable() {
    let mut first = Rng(BLOCKS);
    let mut second = Rng(BLOCKS);
    let mut other = Rng(BLOCKS + 1);
    let sequence: Vec<u64> = (0..SAMPLES).map(|_| first.next()).collect();
    let repeat: Vec<u64> = (0..SAMPLES).map(|_| second.next()).collect();
    let different: Vec<u64> = (0..SAMPLES).map(|_| other.next()).collect();
    assert_eq!(sequence, repeat, "same seed must replay");
    assert_ne!(sequence, different, "adjacent seeds must differ");
}

#[test]
fn generated_blocks_are_monotonic_and_sized() {
    for index in 0..BLOCKS {
        let block = block(index);
        assert_eq!(block.timestamps.len(), SAMPLES, "block {index} timestamps");
        assert_eq!(block.values.len(), SAMPLES, "block {index} values");
        assert!(
            block.timestamps.windows(2).all(|pair| pair[0] <= pair[1]),
            "block {index} timestamps decrease"
        );
        assert_eq!(
            block,
            self::block(index),
            "block {index} is not deterministic"
        );
    }
}

#[test]
fn undamaged_mixed_blocks_decode_to_source() {
    for index in 0..BLOCKS {
        let source = block(index);
        let (timestamps, values) = encode(&source);
        let decoded = decode_timestamps(&timestamps.bytes, timestamps.valid_bits);
        assert_eq!(
            decoded,
            Ok((source.timestamps, None)),
            "block {index} timestamps"
        );
        let decoded = decode_values(&values.bytes, values.valid_bits);
        assert_eq!(decoded, Ok((source.values, None)), "block {index} values");
    }
}

/// Check that a cut stream yields exactly the oracle records that end within
/// the cut. The next record must be a clean end or a truncation error.
fn check_truncated<T: PartialEq + std::fmt::Debug>(
    decoded: &[T],
    error: Option<bool>,
    expected: &[T],
    ends: &[usize],
    valid_bits: usize,
) -> Result<(), String> {
    let complete = ends.iter().take_while(|&&end| end <= valid_bits).count();
    if decoded != &expected[..complete] {
        return Err(format!(
            "decoded {decoded:?}, expected {:?}",
            &expected[..complete]
        ));
    }
    let cursor = if complete == 0 { 0 } else { ends[complete - 1] };
    match error {
        None if cursor == valid_bits => Ok(()),
        Some(true) if cursor < valid_bits => Ok(()),
        other => Err(format!("error {other:?} at bit {cursor} of {valid_bits}")),
    }
}

/// Truncate `stream` to `cut` valid bits and compare the decode with the oracle.
fn check_cut<T: PartialEq + std::fmt::Debug>(
    index: u64,
    label: &str,
    stream: &Stream,
    cut: usize,
    expected: &[T],
    decode: impl Fn(&[u8], usize) -> Result<(Vec<T>, Option<bool>), String>,
) -> Result<(), String> {
    let bytes = &stream.bytes[..cut.div_ceil(8)];
    decode(bytes, cut)
        .and_then(|(decoded, error)| check_truncated(&decoded, error, expected, &stream.ends, cut))
        .map_err(|reason| replay(index, label, bytes, cut, reason))
}

#[test]
fn truncated_mixed_blocks_decode_to_bit_exact_prefix() {
    for index in 0..BLOCKS {
        let source = block(index);
        let (timestamps, values) = encode(&source);
        for cut in timestamps.valid_bits.saturating_sub(8 * TAIL_BYTES)..=timestamps.valid_bits {
            check_cut(
                index,
                "timestamp",
                &timestamps,
                cut,
                &source.timestamps,
                decode_timestamps,
            )
            .unwrap_or_else(|report| panic!("{report}"));
        }
        for cut in values.valid_bits.saturating_sub(8 * TAIL_BYTES)..=values.valid_bits {
            check_cut(index, "value", &values, cut, &source.values, decode_values)
                .unwrap_or_else(|report| panic!("{report}"));
        }
    }
}

/// Check that a damaged byte leaves every record ending before it intact.
/// Later records may decode to other values, but decoding must terminate.
fn check_mutated<T: PartialEq + std::fmt::Debug>(
    decoded: &[T],
    expected: &[T],
    ends: &[usize],
    first_damaged_bit: usize,
) -> Result<(), String> {
    let intact = ends
        .iter()
        .take_while(|&&end| end <= first_damaged_bit)
        .count();
    if decoded.len() < intact || decoded[..intact] != expected[..intact] {
        return Err(format!(
            "damage at bit {first_damaged_bit} changed records before it: {decoded:?}"
        ));
    }
    Ok(())
}

/// Flip each mask into each of the last bytes and check the damaged decode.
fn check_damage<T: PartialEq + std::fmt::Debug>(
    index: u64,
    label: &str,
    stream: &Stream,
    expected: &[T],
    decode: impl Fn(&[u8], usize) -> Result<(Vec<T>, Option<bool>), String>,
) -> Result<(), String> {
    for byte in stream.bytes.len().saturating_sub(TAIL_BYTES)..stream.bytes.len() {
        for mask in MASKS {
            let mut bytes = stream.bytes.clone();
            bytes[byte] ^= mask;
            let first_damaged_bit = byte * 8 + mask.leading_zeros() as usize;
            let outcome = decode(&bytes, stream.valid_bits).and_then(|(decoded, error)| {
                if first_damaged_bit < stream.valid_bits {
                    return check_mutated(&decoded, expected, &stream.ends, first_damaged_bit);
                }
                if decoded == expected && error.is_none() {
                    return Ok(());
                }
                Err(format!(
                    "padding mutation decoded {decoded:?} with terminal error {error:?}, expected {expected:?} and a clean end"
                ))
            });
            outcome.map_err(|reason| replay(index, label, &bytes, stream.valid_bits, reason))?;
        }
    }
    Ok(())
}

#[test]
fn mutated_tail_bytes_keep_intact_records_and_bound_progress() {
    for index in 0..BLOCKS {
        let source = block(index);
        let (timestamps, values) = encode(&source);
        let checked = check_damage(
            index,
            "timestamp",
            &timestamps,
            &source.timestamps,
            decode_timestamps,
        )
        .and_then(|()| check_damage(index, "value", &values, &source.values, decode_values));
        if let Err(report) = checked {
            panic!("{report}");
        }
    }
}

#[test]
fn mutated_first_word_changes_both_decoded_records() {
    // A literal 64-bit zero followed by tag 0 means the next timestamp has
    // the same delta (zero) and the next XOR value repeats the first value.
    let mut bytes = [0; 9];
    assert_eq!(decode_timestamps(&bytes, 65), Ok((vec![0, 0], None)));
    assert_eq!(decode_values(&bytes, 65), Ok((vec![0, 0], None)));

    // Flip the last bit of the first word, keeping the following tag intact.
    bytes[7] ^= 1;
    assert_eq!(decode_timestamps(&bytes, 65), Ok((vec![1, 1], None)));
    assert_eq!(decode_values(&bytes, 65), Ok((vec![1, 1], None)));
}

#[test]
fn mutated_padding_preserves_complete_decodes() {
    // A 64-bit word equal to 1 followed by tag 0 encodes two copies of 1.
    // The last seven bits are outside the 65-bit logical stream.
    let bytes = [0, 0, 0, 0, 0, 0, 0, 1, 0x7f];
    assert_eq!(decode_timestamps(&bytes, 65), Ok((vec![1, 1], None)));
    assert_eq!(decode_values(&bytes, 65), Ok((vec![1, 1], None)));
}
