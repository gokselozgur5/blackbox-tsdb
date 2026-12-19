use blackbox_wal::{scan_recovery, RecoveryAction, RecoveryScan};

const HEADER: &[u8] = b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0";
const A: &[u8] = &[
    0x78, 0x00, 0x67, 0x9b, 8, 0, 7, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
];
const B: &[u8] = &[
    181, 39, 119, 73, 4, 0, 9, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 1, 2, 3, 4,
];
const FRAMES: [&[u8]; 10] = [A, A, A, A, B, A, A, A, A, A];

fn fixture() -> (Vec<u8>, Vec<usize>) {
    let mut bytes = HEADER.to_vec();
    let mut boundaries = vec![bytes.len()];
    for frame in FRAMES {
        bytes.extend_from_slice(frame);
        boundaries.push(bytes.len());
    }
    (bytes, boundaries)
}

#[test]
fn scans_every_terminal_cut_through_256_bytes() {
    let (bytes, boundaries) = fixture();
    assert_eq!(bytes.len() - HEADER.len(), 256);

    for cut in 0..=256 {
        let retained = bytes.len() - cut;
        let boundary = *boundaries.iter().rfind(|&&end| end <= retained).unwrap();
        let action = if retained == boundary {
            RecoveryAction::Keep
        } else {
            RecoveryAction::TruncateIncompleteFrame
        };
        assert_eq!(
            scan_recovery(&bytes[..retained]),
            Ok(RecoveryScan {
                valid_prefix: boundary as u64,
                action,
            }),
            "cut {cut} bytes, retained {retained}"
        );
    }
}
