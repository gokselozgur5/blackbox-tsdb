use blackbox_wal::{decode_record, SealMark, WalRecord};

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
