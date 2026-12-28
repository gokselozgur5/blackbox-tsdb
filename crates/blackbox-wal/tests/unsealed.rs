use std::io;

use blackbox_wal::{AppendIo, RepairIo, Sample, SealMark, SeriesId, WalAppender, WalHeader};

struct Memory(Vec<u8>);

impl RepairIo for Memory {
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

impl AppendIo for Memory {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

const SAMPLE: (SeriesId, Sample) = (
    SeriesId(1),
    Sample {
        t_ns: 1,
        value: 2.0,
    },
);

fn empty_log() -> Memory {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    Memory(header.encode().to_vec())
}

fn reopened_count(log: &mut Memory) -> usize {
    WalAppender::open(log).unwrap().unsealed_records()
}

#[test]
fn an_empty_log_has_no_unsealed_records() {
    assert_eq!(reopened_count(&mut empty_log()), 0);
}

#[test]
fn unsealed_count_survives_a_reopen_and_a_batch_append() {
    let mut log = empty_log();
    let mut wal = WalAppender::open(&mut log).unwrap();
    wal.append(SAMPLE.0, SAMPLE.1).unwrap();
    wal.append_batch(&[SAMPLE, SAMPLE]).unwrap();
    assert_eq!(wal.unsealed_records(), 3);
    assert_eq!(reopened_count(&mut log), 3);
}

#[test]
fn only_a_committed_seal_covers_the_records_its_begin_saw() {
    let mut log = empty_log();
    let mut wal = WalAppender::open(&mut log).unwrap();
    wal.append_batch(&[SAMPLE, SAMPLE, SAMPLE]).unwrap();
    let begin = SealMark::begin(1, 2, b"segment").unwrap();
    wal.append_mark(&begin).unwrap();
    assert_eq!(wal.unsealed_records(), 3);
    wal.append(SAMPLE.0, SAMPLE.1).unwrap();
    assert_eq!(wal.unsealed_records(), 4);
    wal.append_mark(&begin.committed()).unwrap();
    assert_eq!(wal.unsealed_records(), 1);
    assert_eq!(reopened_count(&mut log), 1);

    let mut wal = WalAppender::open(&mut log).unwrap();
    wal.append_mark(&begin).unwrap();
    wal.append_mark(&begin.aborted()).unwrap();
    assert_eq!(wal.unsealed_records(), 1);
    assert_eq!(reopened_count(&mut log), 1);
}

#[test]
fn an_aborted_mark_after_its_commit_restores_the_covered_records() {
    let mut log = empty_log();
    let mut wal = WalAppender::open(&mut log).unwrap();
    wal.append_batch(&[SAMPLE, SAMPLE]).unwrap();
    let begin = SealMark::begin(1, 2, b"segment").unwrap();
    wal.append_mark(&begin).unwrap();
    wal.append_mark(&begin.committed()).unwrap();
    wal.append(SAMPLE.0, SAMPLE.1).unwrap();
    assert_eq!(wal.records_taken_back(&begin.committed()), Some(2));
    let mut wal = WalAppender::open(&mut log).unwrap();
    assert_eq!(wal.records_taken_back(&begin.committed()), Some(2));
    wal.append_mark(&begin.aborted()).unwrap();
    assert_eq!(wal.records_taken_back(&begin.committed()), None);
    assert_eq!(wal.unsealed_records(), 3);
    assert_eq!(reopened_count(&mut log), 3);
}
