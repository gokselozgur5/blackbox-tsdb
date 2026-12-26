use blackbox_wal::{
    decode_record, encode_sample, scan_recovery, AppendError, AppendIo, RecoveryAction, RepairIo,
    Sample, SealMark, SeriesId, StorageError, WalAppender, WalFrame, WalHeader, WalRecord,
};
use std::io;

// Image length 100, image CRC 0x12345678, name `a.seg`.
const BEGIN: &str = "6c55f11d19000000000000000000000000005345414c01000000\
                     640000000000000078563412612e736567";

const COMMITTED: &str = "107cc6ea14000000000000000000000000005345414c02000000\
                         640000000000000078563412";
const ABORTED: &str = "ee71ca1814000000000000000000000000005345414c03000000\
                       640000000000000078563412";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn begin(name: &[u8]) -> Option<SealMark> {
    SealMark::begin(100, 0x1234_5678, name)
}

#[test]
fn a_begin_mark_has_the_documented_bytes() {
    let mark = begin(b"a.seg").unwrap();
    assert_eq!(hex(&mark.encode(16).unwrap()), BEGIN);
}

#[test]
fn a_name_is_one_to_218_bytes_of_utf8() {
    assert!(begin(b"").is_none());
    assert!(begin(&[b'a'; 219]).is_none());
    assert!(begin(b"\xff.seg").is_none());
    let longest = begin(&[b'a'; 218]).unwrap();
    assert_eq!(longest.encode(16).unwrap().len(), 256);
}

#[test]
fn every_kind_has_the_documented_bytes_and_decodes_back() {
    let open = begin(b"a.seg").unwrap();
    let marks = [open.committed(), open.aborted(), open];
    for (mark, golden) in marks.into_iter().zip([COMMITTED, ABORTED, BEGIN]) {
        let bytes = mark.encode(16).unwrap();
        assert_eq!(hex(&bytes), golden);
        let decoded = decode_record(&bytes, 16).unwrap();
        assert_eq!(decoded, (WalRecord::Mark(mark), bytes.len()));
    }
}

// A frame with a valid checksum around an arbitrary mark payload.
fn frame(series: u32, t_ns: i64, payload: &[u8]) -> Vec<u8> {
    let series = SeriesId(series);
    WalFrame {
        series,
        t_ns,
        payload,
    }
    .encode(16)
    .unwrap()
}

#[test]
fn a_frame_that_breaks_the_mark_layout_is_rejected() {
    let good = begin(b"a").unwrap().committed().encode(16).unwrap()[18..].to_vec();
    let with = |at: usize, byte: u8| {
        let mut payload = good.clone();
        payload[at] = byte;
        payload
    };
    let named = [good.as_slice(), b"a"].concat();
    let mut long = [good.as_slice(), &[b'a'; 219]].concat();
    long[4] = 1;
    let bad = [good[..19].to_vec(), good[..9].to_vec(), with(0, b's')];
    let kinds = [with(4, 0), with(4, 4), with(5, 1), with(4, 1), named, long];
    let mut frames: Vec<_> = bad.iter().chain(&kinds).map(|p| frame(0, 0, p)).collect();
    frames.extend([frame(1, 0, &good), frame(0, 1, &good)]);
    for bytes in frames {
        let (offset, len) = (16, bytes.len() - 18);
        let expected = Err(StorageError::BoundsViolation { offset, len });
        assert_eq!(decode_record(&bytes, 16), expected, "{}", hex(&bytes));
    }
}

// A header and one sample for series 1 at 100.
fn log_with_one_sample() -> Vec<u8> {
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    let mut log = header.encode().to_vec();
    let sample = Sample {
        t_ns: 100,
        value: 1.0,
    };
    log.extend(encode_sample(SeriesId(1), sample, 16).unwrap());
    log
}

#[test]
fn every_torn_begin_mark_repairs_to_the_previous_record() {
    let mut log = log_with_one_sample();
    let boundary = log.len();
    let mark = begin(&[b'a'; 218]).unwrap();
    log.extend(mark.encode(boundary as u64).unwrap());
    for cut in boundary + 1..log.len() {
        let scan = scan_recovery(&log[..cut]).unwrap();
        assert_eq!(scan.valid_prefix, boundary as u64, "cut {cut}");
        assert_eq!(scan.action, RecoveryAction::TruncateIncompleteFrame);
    }
}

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

#[test]
fn a_session_keeps_the_sample_order_across_marks() {
    let mut log = Memory(log_with_one_sample());
    let mark = begin(b"a.seg").unwrap();
    let mut wal = WalAppender::open(&mut log).unwrap();
    wal.append_mark(&mark).unwrap();
    wal.append_mark(&mark.committed()).unwrap();
    assert_eq!(wal.written_end(), log.0.len());
    let mut wal = WalAppender::open(&mut log).unwrap();
    let sample = Sample {
        t_ns: 99,
        value: 1.0,
    };
    let early = || StorageError::OutOfOrderTimestamp {
        series: SeriesId(1),
        prev_ns: 100,
        got_ns: 99,
    };
    let refused = Err(AppendError::Storage(early()));
    assert_eq!(wal.append(SeriesId(1), sample), refused);
    log.0.extend(encode_sample(SeriesId(1), sample, 0).unwrap());
    let reopened = WalAppender::open(&mut log).err();
    assert_eq!(reopened, Some(AppendError::Storage(early())));
}
