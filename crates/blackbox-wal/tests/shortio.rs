use blackbox_wal::{AppendError, AppendIo, RepairIo, Sample, SeriesId, WalAppender};
use std::{collections::VecDeque, io};

const HEADER: &[u8] = b"BWAL\x01\0\0\0\0\0\0\0\0\0\0\0";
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
