use blackbox_segment::{
    blocks::{encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
    footer::SegmentView,
};

const TWO_SERIES: &[u8] = include_bytes!("fixtures/segv1-two-series.bin");
const PADDED: &[u8] = include_bytes!("fixtures/segv1-padded.bin");

fn checksum(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte.reverse_bits()) << 24;
        for _ in 0..8 {
            let high_bit = crc & (1 << 31);
            crc <<= 1;
            if high_bit != 0 {
                crc ^= 0x1edc_6f41;
            }
        }
    }
    !crc.reverse_bits()
}

fn first_mismatch(left: &[u8], right: &[u8]) -> Option<usize> {
    left.iter()
        .zip(right)
        .position(|(a, b)| a != b)
        .or_else(|| (left.len() != right.len()).then_some(left.len().min(right.len())))
}

fn assert_same_bytes(golden: &[u8], sealed: &[u8], name: &str) {
    if let Some(offset) = first_mismatch(golden, sealed) {
        panic!(
            "{name}: first failing input at offset {offset}: golden {:02x?} sealed {:02x?}",
            golden.get(offset),
            sealed.get(offset)
        );
    }
}

fn seal(blocks: &[(u32, &[Sample])]) -> Vec<u8> {
    let times = blocks
        .iter()
        .flat_map(|(_, samples)| samples.iter().map(|s| s.t_ns));
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend(times.clone().min().unwrap().to_le_bytes());
    bytes.extend(times.max().unwrap().to_le_bytes());
    bytes.extend((blocks.len() as u32).to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut directory = Vec::new();
    for &(id, samples) in blocks {
        let series_id = SeriesId(id);
        let block = encode_block(series_id, samples).unwrap();
        directory.extend(
            DirectoryEntry {
                series_id,
                sample_count: samples.len() as u32,
                min_t_ns: samples[0].t_ns,
                max_t_ns: samples.last().unwrap().t_ns,
                offset: bytes.len() as u32,
                len: block.len() as u32,
            }
            .to_bytes(),
        );
        bytes.extend(block);
    }
    let index = bytes.len() as u64;
    bytes.extend(&directory);
    bytes.extend(index.to_le_bytes());
    bytes.extend(checksum(&directory).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

#[test]
fn golden_files_open_as_checked_v1_segments() {
    assert_eq!(checksum(b"123456789"), 0xe306_9283);
    assert_eq!(&TWO_SERIES[..4], b"BSEG");
    assert_eq!(&TWO_SERIES[TWO_SERIES.len() - 4..], b"GESB");
    assert_eq!(u16::from_le_bytes(TWO_SERIES[4..6].try_into().unwrap()), 1);
    assert_eq!(
        u32::from_le_bytes(TWO_SERIES[28..32].try_into().unwrap()),
        checksum(&TWO_SERIES[..28])
    );
    let view = SegmentView::open(TWO_SERIES).unwrap();
    assert_eq!(view.header().block_count, 2);
    assert_eq!((view.header().min_t_ns, view.header().max_t_ns), (-11, 29));
    assert!(SegmentView::open(PADDED).is_ok());
    let two = [Sample {
        t_ns: -11,
        value: 1.25,
    }];
    let three = [Sample {
        t_ns: 29,
        value: 1.25,
    }];
    assert_same_bytes(TWO_SERIES, &seal(&[(8, &two), (3, &three)]), "two-series");
}

#[test]
fn golden_files_match_freshly_sealed_bytes() {
    let padded = [
        Sample {
            t_ns: 10,
            value: 1.0,
        },
        Sample {
            t_ns: 11,
            value: 1.0,
        },
    ];
    assert_same_bytes(PADDED, &seal(&[(1, &padded)]), "padded");
}
