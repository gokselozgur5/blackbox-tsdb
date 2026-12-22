use blackbox_wal::{AppendError, AppendIo, RepairIo, Sample, SeriesId, WalAppender};
use std::{collections::VecDeque, io};

const HEADER: &[u8] = b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0";
// Archived WAL v1 frame for series 7 and the sample below.
const FRAME: [u8; 26] = [
    0x78, 0, 0x67, 0x9b, 8, 0, 7, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
];
const SAMPLE: Sample = Sample {
    t_ns: 42,
    value: -0.0,
};

struct Sink {
    bytes: Vec<u8>,
    writes: VecDeque<Result<usize, io::ErrorKind>>,
    synced: bool,
}

impl RepairIo for Sink {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.bytes.clone())
    }

    fn truncate(&mut self, _: u64) -> io::Result<()> {
        panic!("append must preserve existing bytes")
    }

    fn sync(&mut self) -> io::Result<()> {
        self.synced = true;
        Ok(())
    }
}

impl AppendIo for Sink {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let limit = self.writes.pop_front().unwrap_or(Ok(bytes.len()))?;
        let written = limit.min(bytes.len());
        self.bytes.extend_from_slice(&bytes[..written]);
        Ok(written)
    }
}

#[test]
fn zero_progress_terminates_without_changing_the_wal() {
    let mut sink = Sink {
        bytes: HEADER.to_vec(),
        writes: VecDeque::from([Ok(0)]),
        synced: false,
    };
    let result = WalAppender::open(&mut sink)
        .unwrap()
        .append(SeriesId(7), SAMPLE);
    assert_eq!(result, Err(AppendError::Io(io::ErrorKind::WriteZero)));
    assert!(!sink.synced);
    assert_eq!(sink.bytes, HEADER);
}

#[test]
fn interrupted_short_writes_match_full_write() {
    let original = HEADER.to_vec();
    let mut full = Sink {
        bytes: original.clone(),
        writes: VecDeque::new(),
        synced: false,
    };
    WalAppender::open(&mut full)
        .unwrap()
        .append(SeriesId(7), SAMPLE)
        .unwrap();

    let interrupted = Err(io::ErrorKind::Interrupted);
    let mut short = Sink {
        bytes: original.clone(),
        writes: [Ok(1), interrupted, Ok(3), interrupted].repeat(7).into(),
        synced: false,
    };
    WalAppender::open(&mut short)
        .unwrap()
        .append(SeriesId(7), SAMPLE)
        .unwrap();

    assert_eq!(full.bytes, [original.as_slice(), &FRAME].concat());
    assert_eq!(short.bytes, full.bytes);
    assert!(short.synced);
    assert_eq!(short.writes.len(), 1);
}
