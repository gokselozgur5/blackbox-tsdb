use blackbox_wal::{plan_repair, LockedWal, RecoveryAction, RepairIo};
use std::{fs, fs::OpenOptions, path::PathBuf};

struct Fixture(PathBuf);
impl Fixture {
    fn open(&self) -> LockedWal {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.0)
            .unwrap();
        LockedWal::lock(file).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn reports_damage_without_writing_and_agrees_with_a_separate_reopen() {
    let header = b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0";
    let frame = [
        181, 39, 119, 73, 4, 0, 9, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 1, 2, 3, 4,
    ];
    let prefix = [header.as_slice(), &frame].concat();
    let mut corrupt = frame;
    corrupt[0] ^= 1;
    for (tail, action) in [
        (&frame[..7], RecoveryAction::TruncateIncompleteFrame),
        (corrupt.as_slice(), RecoveryAction::TruncateChecksumMismatch),
    ] {
        let original = [prefix.as_slice(), tail].concat();
        let path = std::env::temp_dir().join(format!("blackbox-readonly-{}", std::process::id()));
        fs::File::create_new(&path).unwrap();
        let fixture = Fixture(path);
        fs::write(&fixture.0, &original).unwrap();
        let mut wal = fixture.open();
        let plan = plan_repair(&mut wal).unwrap();
        assert_eq!(plan.scan().valid_prefix, prefix.len() as u64);
        assert_eq!(plan.scan().action, action);
        assert_eq!(plan.rejected_suffix_len(), tail.len() as u64);
        assert_eq!(fs::read(&fixture.0).unwrap(), original);
        assert_eq!(plan.apply().unwrap(), prefix);
        drop(wal);
        assert_eq!(fixture.open().read_snapshot().unwrap(), prefix);
    }
}
