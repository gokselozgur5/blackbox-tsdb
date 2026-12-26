use blackbox_segment::{
    blocks::{encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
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
    assert_eq!(found(&image)[0].0, Region::Undetermined);
}

/// Seal one single-sample block per series, returning the image and directory start.
fn sealed(blocks: u32) -> (Vec<u8>, usize) {
    let sample = Sample {
        t_ns: 0,
        value: 0.0,
    };
    let mut image = b"BSEG\x01\0\0\0".to_vec();
    image.extend([0; 16]);
    image.extend(blocks.to_le_bytes());
    image.extend(checksum(&image).to_le_bytes());
    let mut directory = Vec::new();
    for id in 0..blocks {
        let block = encode_block(SeriesId(id), &[sample]).unwrap();
        let entry = DirectoryEntry {
            series_id: SeriesId(id),
            sample_count: 1,
            min_t_ns: 0,
            max_t_ns: 0,
            offset: image.len() as u32,
            len: block.len() as u32,
        };
        directory.extend(entry.to_bytes());
        image.extend(block);
    }
    let index = image.len();
    image.extend(&directory);
    image.extend((index as u64).to_le_bytes());
    image.extend(checksum(&directory).to_le_bytes());
    image.extend(b"GESB");
    (image, index)
}

#[test]
fn leaves_a_one_byte_directory_checksum_error_undetermined() {
    let (mut image, index) = sealed(5945);
    assert_eq!(found(&image), []);
    let end = image.len() - 16;
    assert_eq!(end - index, 190_240);
    let before = checksum(&image[index..end]);
    image[index + 8] ^= 0xdf;
    assert_eq!(before ^ checksum(&image[index..end]), 0x4c00_0000);
    let expected = (index..image.len(), SegmentError::DirectoryChecksumMismatch);
    assert_eq!(spans(&image), [expected]);
    assert_eq!(found(&image)[0].0, Region::Undetermined);
}

#[test]
fn states_that_two_damaged_directory_bytes_can_read_as_footer_damage() {
    let end = ORIGINAL.len() - 16;
    let index = end - 64;
    // Either byte alone is still attributed to the directory.
    for (offset, mask) in [(index, 81), (index + 43, 53)] {
        let findings = found(&flipped(offset, mask));
        assert_eq!(findings, [(Region::Directory, index..end)]);
    }
    // Both together look like one damaged footer checksum byte.
    let mut image = flipped(index, 81);
    image[index + 43] ^= 53;
    let expected = (end..image.len(), SegmentError::DirectoryChecksumMismatch);
    assert_eq!(spans(&image), [expected]);
    assert_eq!(found(&image)[0].0, Region::Footer);
}
