use blackbox_cli::{stream_range, IngestSample, IngestStore};
use blackbox_wal::{
    AppendIo, RepairIo, Sample, SealMark, SeriesId, WalAppender, WalFrame, WalHeader,
};
use std::{fs, io};

struct Memory(Vec<u8>);

impl RepairIo for Memory {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }
    fn truncate(&mut self, _: u64) -> io::Result<()> {
        unreachable!()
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

fn one_sample_log() -> Vec<u8> {
    let header = WalHeader {
        flags: 0,
        created_ns: 1,
    };
    let mut bytes = header.encode().to_vec();
    let sample = WalFrame {
        series: SeriesId(1),
        t_ns: 100,
        payload: &[0; 8],
    };
    bytes.extend(sample.encode(16).unwrap());
    bytes
}

/// Opens a store on `bytes` and returns the result with the log left behind.
fn open_log(name: &str, bytes: &[u8]) -> (io::Result<Vec<IngestSample>>, Vec<u8>) {
    let dir = std::env::temp_dir().join(format!("blackbox-marks-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("ingest.wal");
    fs::write(&path, bytes).unwrap();
    let opened = IngestStore::open(&dir).map(|store| store.accepted().to_vec());
    let after = fs::read(&path).unwrap();
    fs::remove_dir_all(dir).unwrap();
    (opened, after)
}

#[test]
fn opens_a_log_without_seal_marks() {
    let (opened, _) = open_log("plain", &one_sample_log());
    let accepted = opened.unwrap();
    assert_eq!(accepted.len(), 1);
    assert_eq!(accepted[0].series, SeriesId(1));
    assert_eq!(accepted[0].sample.t_ns, 100);
}

#[test]
fn refuses_seal_marks_by_name_and_keeps_the_log() {
    let mut log = Memory(one_sample_log());
    assert_eq!(log.0.len(), 42);
    let begin = SealMark::begin(4, 0xdeadbeef, b"g1.seg").unwrap();
    let mut wal = WalAppender::open(&mut log).unwrap();
    wal.append_mark(&begin).unwrap();
    wal.append_mark(&begin.committed()).unwrap();
    let (opened, after) = open_log("sealed", &log.0);
    assert_eq!(after, log.0);
    let error = opened.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    let message = error.to_string();
    assert!(message.contains("seal mark"), "{message}");
    assert!(message.contains("offset 42"), "{message}");
}

#[test]
fn refused_open_keeps_a_torn_tail() {
    let mut log = Memory(one_sample_log());
    let begin = SealMark::begin(4, 0xdeadbeef, b"g1.seg").unwrap();
    let mut wal = WalAppender::open(&mut log).unwrap();
    wal.append_mark(&begin).unwrap();
    wal.append_mark(&begin.committed()).unwrap();
    log.0.extend([1, 2, 3]);
    let (opened, after) = open_log("sealed-torn", &log.0);
    let error = opened.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    let message = error.to_string();
    assert!(message.contains("seal mark"), "{message}");
    assert!(message.contains("offset 42"), "{message}");
    assert_eq!(after, log.0);
}

#[test]
fn repairs_a_torn_tail_without_seal_marks() {
    let mut log = one_sample_log();
    log.extend([1, 2, 3]);
    let (opened, after) = open_log("torn", &log);
    assert_eq!(opened.unwrap().len(), 1);
    assert_eq!(after, one_sample_log());
}

#[test]
fn an_empty_log_opens_as_a_new_store() {
    let dir = std::env::temp_dir().join(format!("blackbox-marks-empty-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("ingest.wal");
    fs::write(&path, []).unwrap();
    let mut out = Vec::new();
    stream_range(&dir, 0, 9, &[], &mut out).unwrap();
    assert!(out.is_empty());
    let mut store = IngestStore::open(&dir).unwrap();
    assert_eq!(fs::read(&path).unwrap().len(), 16);
    let sample = Sample {
        t_ns: 5,
        value: 1.5,
    };
    let series = SeriesId(1);
    store.append(IngestSample { series, sample }).unwrap();
    drop(store);
    stream_range(&dir, 0, 9, &[series], &mut out).unwrap();
    assert!(!out.is_empty());
    let written = fs::read(&path).unwrap();
    // A second open keeps the records and adds no header.
    let reopened = IngestStore::open(&dir).unwrap();
    assert_eq!(reopened.accepted_seq(), 1);
    drop(reopened);
    assert_eq!(fs::read(&path).unwrap(), written);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_cut_header_is_still_an_error() {
    for len in [1, 15] {
        let cut = one_sample_log()[..len].to_vec();
        let (opened, after) = open_log(&format!("cut-{len}"), &cut);
        assert!(opened.is_err(), "{len} bytes");
        assert_eq!(after, cut);
    }
}
