use blackbox_wal::{scan_recovery, RecoveryAction, RecoveryScan, SeriesId, StorageError, WalFrame};

const HEADER: [u8; 16] = [0x42, 0x57, 0x41, 0x4c, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const A: [u8; 26] = [
    0x78, 0x00, 0x67, 0x9b, 8, 0, 7, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
];
const B: [u8; 26] = [
    0xad, 0xae, 0xe3, 0x5c, 8, 0, 7, 0, 0, 0, 43, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xf8, 0x3f,
];

#[test]
fn scans_every_tail_cut_without_changing_input() {
    for retained in 0..=B.len() {
        let bytes = [HEADER.as_slice(), &A, &B[..retained]].concat();
        let original = bytes.clone();
        let expected = match retained {
            0 => RecoveryScan {
                valid_prefix: 42,
                action: RecoveryAction::Keep,
            },
            26 => RecoveryScan {
                valid_prefix: 68,
                action: RecoveryAction::Keep,
            },
            _ => RecoveryScan {
                valid_prefix: 42,
                action: RecoveryAction::TruncateIncompleteFrame,
            },
        };
        assert_eq!(scan_recovery(&bytes), Ok(expected), "retained {retained}");
        assert_eq!(bytes, original);
    }
}

#[test]
fn proposes_truncation_for_a_terminal_checksum_mismatch() {
    let mut bytes = [HEADER.as_slice(), &A, &B].concat();
    bytes[67] ^= 1;
    let original = bytes.clone();
    assert_eq!(
        scan_recovery(&bytes),
        Ok(RecoveryScan {
            valid_prefix: 42,
            action: RecoveryAction::TruncateChecksumMismatch,
        })
    );
    assert_eq!(bytes, original);
}

#[test]
fn distinguishes_incomplete_and_checksum_damaged_final_frames() {
    let mut bytes = [HEADER.as_slice(), &A, &B].concat();
    let incomplete = scan_recovery(&bytes[..67]).unwrap();
    bytes[67] ^= 1;
    let damaged = scan_recovery(&bytes).unwrap();

    assert_eq!(incomplete.valid_prefix, 42);
    assert_eq!(damaged.valid_prefix, 42);
    assert_ne!(incomplete.action, damaged.action);
}

#[test]
fn refuses_checksum_damage_before_verified_downstream_data() {
    let mut bytes = [HEADER.as_slice(), &A, &B].concat();
    bytes[41] ^= 1;
    assert!(matches!(
        scan_recovery(&bytes),
        Err(StorageError::CorruptFrame { offset: 16, .. })
    ));
}

#[test]
fn refuses_a_forged_length_that_hides_a_verified_frame() {
    let mut bytes = [HEADER.as_slice(), &A, &B].concat();
    // One length points exactly to EOF and the other extends past EOF.
    bytes[20..22].copy_from_slice(&34u16.to_le_bytes());
    assert!(matches!(
        scan_recovery(&bytes),
        Err(StorageError::CorruptFrame { offset: 16, .. })
    ));
    bytes[20..22].copy_from_slice(&u16::MAX.to_le_bytes());
    assert_eq!(
        scan_recovery(&bytes),
        Err(StorageError::BoundsViolation {
            offset: 16,
            len: 18 + usize::from(u16::MAX),
        })
    );
}

#[test]
fn rejects_short_file_headers() {
    for retained in 0..HEADER.len() {
        assert_eq!(
            scan_recovery(&HEADER[..retained]),
            Err(StorageError::BoundsViolation {
                offset: 0,
                len: HEADER.len(),
            })
        );
    }
    assert_eq!(
        scan_recovery(&HEADER),
        Ok(RecoveryScan {
            valid_prefix: 16,
            action: RecoveryAction::Keep,
        })
    );
}

#[test]
fn refuses_checksum_damage_with_unexplained_trailing_bytes() {
    let mut bytes = [HEADER.as_slice(), &A, &B, &[0]].concat();
    bytes[67] ^= 1;
    assert!(matches!(
        scan_recovery(&bytes),
        Err(StorageError::CorruptFrame { offset: 42, .. })
    ));
}

/// A torn final frame whose payload parses as many overlapping frames.
fn torn_overlapping_candidates() -> Vec<u8> {
    let mut bytes = HEADER.to_vec();
    bytes.extend_from_slice(&[1; 1024]);
    bytes[20..22].copy_from_slice(&u16::MAX.to_le_bytes());
    bytes
}

#[test]
fn truncates_a_torn_tail_of_overlapping_candidates() {
    assert_eq!(
        scan_recovery(&torn_overlapping_candidates()),
        Ok(RecoveryScan {
            valid_prefix: 16,
            action: RecoveryAction::TruncateIncompleteFrame,
        })
    );
}

#[test]
fn refuses_overlapping_candidates_before_a_verified_frame() {
    let bytes = [torn_overlapping_candidates().as_slice(), &B].concat();
    assert_eq!(
        scan_recovery(&bytes),
        Err(StorageError::BoundsViolation {
            offset: 16,
            len: 18 + usize::from(u16::MAX),
        })
    );
}

fn zero_filled_frame() -> Vec<u8> {
    let frame = WalFrame {
        series: SeriesId(7),
        t_ns: 44,
        payload: &[0; u16::MAX as usize],
    };
    frame.encode(42).unwrap()
}

#[test]
fn truncates_a_large_zero_filled_torn_final_frame() {
    let frame = zero_filled_frame();
    for retained in [2048, 4096, frame.len() - 1] {
        let bytes = [HEADER.as_slice(), &A, &frame[..retained]].concat();
        let expected = RecoveryScan {
            valid_prefix: 42,
            action: RecoveryAction::TruncateIncompleteFrame,
        };
        assert_eq!(scan_recovery(&bytes), Ok(expected), "retained {retained}");
    }
}

#[test]
fn refuses_a_damaged_zero_filled_frame_before_a_verified_frame() {
    // A forged length runs past the end and hides the valid frame after the zeros.
    let frame = zero_filled_frame();
    let bytes = [HEADER.as_slice(), &A, &frame[..4096], &B].concat();
    assert_eq!(
        scan_recovery(&bytes),
        Err(StorageError::BoundsViolation {
            offset: 42,
            len: frame.len(),
        })
    );
}
