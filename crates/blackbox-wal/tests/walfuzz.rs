use blackbox_wal::{plan_repair, scan_recovery, RecoveryAction, RecoveryScan};
use blackbox_wal::{RepairError, RepairIo, StorageError};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};

type Expected = Result<RecoveryScan, StorageError>;

/// CRC-32C in its non-reflected form, so the reference shares no code with the library.
fn reference_crc(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(byte.reverse_bits()) << 24;
        for _ in 0..8 {
            let feedback = if crc >> 31 == 1 { 0x1edc_6f41 } else { 0 };
            crc = (crc << 1) ^ feedback;
        }
    }
    !crc.reverse_bits()
}

/// Builds a log and returns it with the header end followed by every frame end.
fn build_log(payloads: &[&[u8]]) -> (Vec<u8>, Vec<usize>) {
    let mut bytes = b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0".to_vec();
    let mut ends = vec![bytes.len()];
    for (index, payload) in payloads.iter().enumerate() {
        let mut body = u16::try_from(payload.len()).unwrap().to_le_bytes().to_vec();
        body.extend_from_slice(&7_u32.to_le_bytes());
        body.extend_from_slice(&(index as i64).to_le_bytes());
        body.extend_from_slice(payload);
        bytes.extend_from_slice(&reference_crc(&body).to_le_bytes());
        bytes.extend_from_slice(&body);
        ends.push(bytes.len());
    }
    (bytes, ends)
}

struct MemoryWal(Vec<u8>);

impl RepairIo for MemoryWal {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }

    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn verify(input: &[u8], expected: &Expected) {
    assert_eq!(&scan_recovery(input), expected, "scan");
    let mut wal = MemoryWal(input.to_vec());
    let planned = plan_repair(&mut wal).map(|plan| plan.scan());
    let agrees = match (&planned, expected) {
        (Ok(actual), Ok(wanted)) => actual == wanted,
        (Err(RepairError::InvalidWal(actual)), Err(wanted)) => actual == wanted,
        _ => false,
    };
    assert!(agrees, "plan: {planned:?}, expected {expected:?}");
    assert!(wal.0 == input, "planning changed the stored bytes");
    let repaired = plan_repair(&mut wal).and_then(|plan| plan.apply());
    let kept = expected
        .as_ref()
        .map_or(input.len(), |scan| scan.valid_prefix as usize);
    assert_eq!(repaired.is_ok(), expected.is_ok(), "apply");
    assert!(wal.0 == input[..kept], "repair kept the wrong bytes");
}

/// Stops at the first input that panics or disagrees with the reference.
fn check(case: &str, input: &[u8], expected: Expected) {
    if catch_unwind(AssertUnwindSafe(|| verify(input, &expected))).is_err() {
        let shown = &input[..input.len().min(256)];
        panic!(
            "first failing input: {case}, {} bytes, leading bytes {shown:02x?}",
            input.len()
        );
    }
}

/// The reference result for a log whose frame at `start` no longer matches its checksum.
fn damaged(input: &[u8], start: usize, is_last: bool) -> Expected {
    let word = |at: usize| u32::from_le_bytes(input[at..at + 4].try_into().unwrap());
    let len = u16::from_le_bytes([input[start + 4], input[start + 5]]);
    let end = start + 18 + usize::from(len);
    let (error, action) = if end > input.len() {
        let error = StorageError::BoundsViolation {
            offset: start as u64,
            len: end - start,
        };
        (error, RecoveryAction::TruncateIncompleteFrame)
    } else {
        let error = StorageError::CorruptFrame {
            offset: start as u64,
            expected_crc: word(start),
            actual_crc: reference_crc(&input[start + 4..end]),
        };
        (error, RecoveryAction::TruncateChecksumMismatch)
    };
    let reaches_end = end >= input.len();
    if is_last && reaches_end {
        return Ok(RecoveryScan {
            valid_prefix: start as u64,
            action,
        });
    }
    Err(error)
}

#[test]
fn refuses_a_flipped_payload_bit_in_the_middle_of_three_frames() {
    let (mut input, ends) = build_log(&[b"first", b"second", b"third"]);
    input[ends[1] + 18] ^= 1;
    let expected = damaged(&input, ends[1], false);
    assert!(matches!(expected, Err(StorageError::CorruptFrame { .. })));
    check("middle payload bit 0", &input, expected);
}

/// The reference result for a log cut after `retained` bytes.
fn cut(ends: &[usize], retained: usize) -> Expected {
    let boundary = *ends.iter().rfind(|&&end| end <= retained).unwrap();
    let action = if retained == boundary {
        RecoveryAction::Keep
    } else {
        RecoveryAction::TruncateIncompleteFrame
    };
    Ok(RecoveryScan {
        valid_prefix: boundary as u64,
        action,
    })
}

#[test]
fn recovers_every_tail_cut_including_truncated_length_fields() {
    let (input, ends) = build_log(&[b"first", b"", b"third"]);
    for retained in ends[0]..=input.len() {
        let case = format!("cut to {retained}");
        check(&case, &input[..retained], cut(&ends, retained));
    }
}

/// A fixed-seed xorshift generator, so that every run replays the same corpus.
struct Corpus(u64);

impl Corpus {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }

    fn payload(&mut self) -> Vec<u8> {
        let len = self.below(33);
        (0..len).map(|_| self.below(256) as u8).collect()
    }
}

#[test]
fn seeded_logs_survive_every_frame_bit_flip_and_tail_cut() {
    let mut corpus = Corpus(0x5eed_0069);
    for log in 0..24 {
        let payloads = [corpus.payload(), corpus.payload(), corpus.payload()];
        let (input, ends) = build_log(&[&payloads[0], &payloads[1], &payloads[2]]);
        for retained in ends[0]..=input.len() {
            let case = format!("log {log}, cut to {retained}");
            check(&case, &input[..retained], cut(&ends, retained));
        }
        for bit in ends[0] * 8..input.len() * 8 {
            let mut flipped = input.clone();
            flipped[bit / 8] ^= 1 << (bit % 8);
            let frame = ends.iter().rposition(|&end| end <= bit / 8).unwrap();
            let expected = damaged(&flipped, ends[frame], frame == 2);
            check(&format!("log {log}, flip bit {bit}"), &flipped, expected);
        }
    }
}

#[test]
fn refuses_interior_damage_around_a_maximum_payload() {
    let large = vec![0xff; usize::from(u16::MAX)];
    let (input, ends) = build_log(&[b"first", &large, b"third"]);
    check("maximum payload, intact", &input, cut(&ends, input.len()));
    let mut corpus = Corpus(0x5eed_ffff);
    for _ in 0..32 {
        let byte = ends[1] + corpus.below(ends[2] - ends[1]);
        let mut flipped = input.clone();
        flipped[byte] ^= 1 << corpus.below(8);
        let expected = damaged(&flipped, ends[1], false);
        check(&format!("maximum payload, byte {byte}"), &flipped, expected);
    }
}

// The 0xff filler keeps the downstream frame search inside its work budget.
// Fillers that look like many short frames make the scanner refuse the repair.
#[test]
fn recovers_a_torn_or_damaged_maximum_payload_tail() {
    let large = vec![0xff; usize::from(u16::MAX)];
    let (input, ends) = build_log(&[b"first", b"second", &large]);
    let mut corpus = Corpus(0x5eed_7a11);
    let mut cuts: Vec<usize> = (ends[2]..=ends[2] + 19).collect();
    cuts.extend([input.len() - 1, input.len()]);
    cuts.extend((0..32).map(|_| ends[2] + corpus.below(input.len() - ends[2])));
    for retained in cuts {
        let case = format!("maximum tail, cut to {retained}");
        check(&case, &input[..retained], cut(&ends, retained));
    }
    let mut flipped = input.clone();
    flipped[input.len() - 1] ^= 1;
    let expected = damaged(&flipped, ends[2], true);
    check("maximum tail, last bit", &flipped, expected);
}
