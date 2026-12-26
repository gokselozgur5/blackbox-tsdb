use blackbox_segment::{
    footer::{SegmentError, SegmentView},
    scrub::{scrub, Region},
};

const ORIGINAL: &[u8] = include_bytes!("fixtures/segv1-two-series.bin");

fn flipped(offset: usize, mask: u8) -> Vec<u8> {
    let mut image = ORIGINAL.to_vec();
    image[offset] ^= mask;
    image
}

fn found(image: &[u8]) -> Vec<(Region, std::ops::Range<usize>)> {
    scrub(image)
        .into_iter()
        .map(|finding| (finding.region, finding.span))
        .collect()
}

#[test]
fn names_a_damaged_header() {
    assert_eq!(found(ORIGINAL), []);
    for offset in 0..32 {
        assert_eq!(found(&flipped(offset, 1)), [(Region::Header, 0..32)]);
    }
}

#[test]
fn tells_footer_damage_from_directory_damage() {
    let end = ORIGINAL.len() - 16;
    let index = end - 64;
    for offset in end..ORIGINAL.len() {
        for mask in 1..=u8::MAX {
            let findings = found(&flipped(offset, mask));
            assert_eq!(findings, [(Region::Footer, end..ORIGINAL.len())]);
        }
    }
    for offset in index..end {
        for mask in 1..=u8::MAX {
            let findings = found(&flipped(offset, mask));
            assert_eq!(findings, [(Region::Directory, index..end)]);
        }
    }
}

#[test]
fn reports_four_damaged_copies_by_region() {
    let view = SegmentView::open(ORIGINAL).unwrap();
    let (entry, _) = view.blocks().next().unwrap();
    let block = entry.offset as usize..(entry.offset + entry.len) as usize;
    let end = ORIGINAL.len() - 16;
    let copies = [8, end - 64, block.start + 20, end + 8].map(|offset| flipped(offset, 1));
    let findings: Vec<_> = copies.iter().flat_map(|copy| found(copy)).collect();
    let expected = [
        (Region::Header, 0..32),
        (Region::Directory, end - 64..end),
        (Region::Data, block.clone()),
        (Region::Footer, end..ORIGINAL.len()),
    ];
    assert_eq!(findings, expected);

    // A damaged block behind a damaged directory is never reached.
    let mut both = flipped(block.start + 20, 1);
    both[end - 64] ^= 1;
    assert_eq!(found(&both), [(Region::Directory, end - 64..end)]);
}

#[test]
fn reports_header_bounds_that_no_block_reaches() {
    let mut image = ORIGINAL.to_vec();
    image[16] += 1;
    let checksum = !image[..28].iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 * (crc & 1))
        })
    });
    image[28..32].copy_from_slice(&checksum.to_le_bytes());
    assert_eq!(found(&image), [(Region::Header, 0..32)]);
}

#[test]
fn agrees_with_open_on_damaged_and_truncated_images() {
    for offset in 0..ORIGINAL.len() {
        let image = flipped(offset, 1);
        assert!(SegmentView::open(&image).is_err(), "offset {offset}");
        assert!(!scrub(&image).is_empty(), "offset {offset}");
    }
    for length in 0..ORIGINAL.len() {
        assert!(!scrub(&ORIGINAL[..length]).is_empty(), "length {length}");
    }
}

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 * (crc & 1))
        })
    })
}

fn spans(image: &[u8]) -> Vec<(std::ops::Range<usize>, SegmentError)> {
    scrub(image)
        .into_iter()
        .map(|finding| (finding.span, finding.error))
        .collect()
}

#[test]
fn leaves_a_two_byte_footer_checksum_error_undetermined() {
    let end = ORIGINAL.len() - 16;
    let mut image = flipped(end + 8, 1);
    image[end + 9] ^= 1;
    let expected = (
        end - 64..image.len(),
        SegmentError::DirectoryChecksumMismatch,
    );
    assert_eq!(spans(&image), [expected]);
}
