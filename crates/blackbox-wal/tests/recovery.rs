use blackbox_wal::{scan_recovery, RecoveryAction, RecoveryScan};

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
                action: RecoveryAction::Truncate,
            },
        };
        assert_eq!(scan_recovery(&bytes), Ok(expected), "retained {retained}");
        assert_eq!(bytes, original);
    }
}
