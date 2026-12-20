use std::{fs, fs::OpenOptions};

use blackbox_wal::{
    decode_sample, encode_sample, AppendError, LockedWal, RepairIo, Sample, SeriesId, StorageError,
    WalAppender, WalHeader, WAL_HEADER_LEN,
};

// Independently archived WAL v1 header. Little-endian, not produced by the crate.
const HEADER: [u8; WAL_HEADER_LEN] = [
    0x42, 0x57, 0x41, 0x4c, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];
const FRAME_A: [u8; 26] = [
    0x78, 0x00, 0x67, 0x9b, 0x08, 0x00, 0x07, 0x00, 0x00, 0x00, 0x2a, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80,
];
const FRAME_B: [u8; 26] = [
    0xad, 0xae, 0xe3, 0x5c, 0x08, 0x00, 0x07, 0x00, 0x00, 0x00, 0x2b, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xf8, 0x3f,
];

fn first_failing_offset(actual: &[u8], expected: &[u8]) -> Option<usize> {
    let shared = actual.len().min(expected.len());
    for offset in 0..shared {
        if actual[offset] != expected[offset] {
            return Some(offset);
        }
    }
    (actual.len() != expected.len()).then_some(shared)
}

fn assert_bytes(label: &str, actual: &[u8], expected: &[u8]) {
    if let Some(offset) = first_failing_offset(actual, expected) {
        panic!(
            "{label}: first failing input at byte {offset}: actual {:?} expected {:?}",
            actual.get(offset),
            expected.get(offset),
        );
    }
}

#[test]
fn serialized_header_matches_archived_fixture() {
    assert_eq!(&HEADER[..4], b"BWAL");
    assert_eq!(u16::from_le_bytes([HEADER[4], HEADER[5]]), 1);
    assert_eq!(u16::from_le_bytes([HEADER[6], HEADER[7]]), 0);
    assert_eq!(i64::from_le_bytes(HEADER[8..].try_into().unwrap()), 0);

    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    assert_bytes("header", &header.encode(), &HEADER);
    assert_eq!(WalHeader::decode(&HEADER), Ok(header));
}

#[test]
fn serialized_frames_match_archived_fixtures() {
    for (fixture, t_ns, bits) in [
        (FRAME_A, 42, 0x8000_0000_0000_0000),
        (FRAME_B, 43, 0x3ff8_0000_0000_0000),
    ] {
        assert_eq!(u16::from_le_bytes([fixture[4], fixture[5]]), 8);
        assert_eq!(u32::from_le_bytes(fixture[6..10].try_into().unwrap()), 7);
        assert_eq!(
            i64::from_le_bytes(fixture[10..18].try_into().unwrap()),
            t_ns
        );
        assert_eq!(u64::from_le_bytes(fixture[18..].try_into().unwrap()), bits);

        let sample = Sample {
            t_ns,
            value: f64::from_bits(bits),
        };
        let encoded = encode_sample(SeriesId(7), sample, 16).unwrap();
        assert_bytes("frame", &encoded, &fixture);
        let (series, decoded, consumed) = decode_sample(&fixture, 16).unwrap();
        assert_eq!(series, SeriesId(7));
        assert_eq!(decoded.t_ns, t_ns);
        assert_eq!(decoded.value.to_bits(), bits);
        assert_eq!(consumed, fixture.len());
    }
}

#[test]
fn reopens_a_previously_written_archived_log() {
    let dir = std::env::temp_dir().join(format!("blackbox-walv1-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("samples.wal");
    let archived = [HEADER.as_slice(), FRAME_A.as_slice(), FRAME_B.as_slice()].concat();
    fs::write(&path, &archived).unwrap();

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let mut wal = LockedWal::lock(file).unwrap();
    WalAppender::open(&mut wal).unwrap();
    let bytes = wal.read_snapshot().unwrap();
    assert_bytes("reopened log", &bytes, &archived);

    let mut offset = WAL_HEADER_LEN;
    for (t_ns, bits) in [(42, 0x8000_0000_0000_0000), (43, 0x3ff8_0000_0000_0000)] {
        let (series, sample, consumed) = decode_sample(&bytes[offset..], offset as u64).unwrap();
        assert_eq!(series, SeriesId(7));
        assert_eq!(sample.t_ns, t_ns);
        assert_eq!(sample.value.to_bits(), bits);
        offset += consumed;
    }
    assert_eq!(offset, bytes.len());
    drop(wal);
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&dir).unwrap();
}

#[test]
fn rejects_unknown_format_revision_without_modifying_the_file() {
    let dir = std::env::temp_dir().join(format!("blackbox-walv1-rev-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("samples.wal");
    let mut unknown = HEADER;
    unknown[4] = 2;
    fs::write(&path, unknown).unwrap();

    assert_eq!(
        WalHeader::decode(&unknown),
        Err(StorageError::UnsupportedVersion(2)),
    );

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let mut wal = LockedWal::lock(file).unwrap();
    assert_eq!(
        WalAppender::open(&mut wal).err(),
        Some(AppendError::Storage(StorageError::UnsupportedVersion(2))),
    );
    let bytes = wal.read_snapshot().unwrap();
    assert_bytes("unknown revision", &bytes, &unknown);
    drop(wal);
    assert_eq!(fs::read(&path).unwrap(), unknown);
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&dir).unwrap();
}

#[test]
fn detects_changed_byte_order() {
    let mut swapped_header = HEADER;
    swapped_header[4..6].copy_from_slice(&1u16.to_be_bytes());
    assert_eq!(first_failing_offset(&swapped_header, &HEADER), Some(4));
    assert_eq!(u16::from_be_bytes([HEADER[4], HEADER[5]]), 256);
    assert_eq!(
        WalHeader::decode(&swapped_header),
        Err(StorageError::UnsupportedVersion(256)),
    );

    let mut swapped_frame = FRAME_B;
    swapped_frame[18..].reverse();
    assert_eq!(first_failing_offset(&swapped_frame, &FRAME_B), Some(18));
    assert_eq!(
        u64::from_be_bytes(FRAME_B[18..].try_into().unwrap()),
        0x0000_0000_0000_f83f,
    );
    assert!(matches!(
        decode_sample(&swapped_frame, 16),
        Err(StorageError::CorruptFrame { offset: 16, .. }),
    ));
}
