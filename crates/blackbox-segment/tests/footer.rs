use blackbox_segment::footer::{SegmentError, SegmentView};

// Use the normal polynomial and reverse each input byte for CRC-32C.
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

#[test]
fn independent_checksum_matches_the_castagnoli_check_value() {
    assert_eq!(checksum(b"123456789"), 0xe306_9283);
}

const INDEX: usize = 104;

fn image() -> Vec<u8> {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend((-11i64).to_le_bytes());
    bytes.extend(29i64.to_le_bytes());
    bytes.extend(2u32.to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut directory = Vec::new();
    for (id, time) in [(8u32, -11i64), (3, 29)] {
        let offset = bytes.len() as u32;
        let mut body = Vec::new();
        for field in [id, 1, 160, 64] {
            body.extend(field.to_le_bytes());
        }
        body.extend(time.to_be_bytes());
        body.extend(1.25f64.to_bits().to_be_bytes());
        bytes.extend(checksum(&body).to_le_bytes());
        bytes.extend(body);
        directory.extend(id.to_le_bytes());
        directory.extend(1u32.to_le_bytes());
        directory.extend(time.to_le_bytes());
        directory.extend(time.to_le_bytes());
        directory.extend(offset.to_le_bytes());
        directory.extend(36u32.to_le_bytes());
    }
    assert_eq!(bytes.len(), INDEX);
    bytes.extend(&directory);
    bytes.extend((INDEX as u64).to_le_bytes());
    bytes.extend(checksum(&directory).to_le_bytes());
    bytes.extend(b"GESB");
    bytes
}

#[test]
fn opens_an_independently_framed_two_block_image() {
    let bytes = image();
    let view = SegmentView::open(&bytes).unwrap();
    assert_eq!(view.header().block_count, 2);
    assert_eq!((view.header().min_t_ns, view.header().max_t_ns), (-11, 29));
    let mut blocks = view.blocks();
    let (entry, block) = blocks.next().unwrap();
    assert_eq!(entry.series_id.0, 3);
    assert_eq!(block, &bytes[68..104]);
    let (entry, block) = blocks.next().unwrap();
    assert_eq!(entry.series_id.0, 8);
    assert_eq!(block, &bytes[32..68]);
    assert!(blocks.next().is_none());
}

#[test]
fn rejects_a_changed_payload() {
    let mut bytes = image();
    bytes[67] ^= 1;
    assert!(matches!(
        SegmentView::open(&bytes),
        Err(SegmentError::Block {
            offset: 32,
            error: blackbox_segment::blocks::BlockError::ChecksumMismatch { .. },
        })
    ));
}

#[test]
fn rejects_directory_offsets_outside_the_file_or_offset_domain() {
    let original = image();
    let footer = original.len() - 16;
    for offset in [31, original.len() as u64 + 1, u64::MAX] {
        let mut bytes = original.clone();
        bytes[footer..footer + 8].copy_from_slice(&offset.to_le_bytes());
        assert_eq!(
            SegmentView::open(&bytes).unwrap_err(),
            SegmentError::InvalidDirectoryOffset
        );
    }
}

#[test]
fn rejects_truncation_and_appended_bytes() {
    let mut bytes = image();
    for end in 0..bytes.len() {
        assert!(SegmentView::open(&bytes[..end]).is_err());
    }
    bytes.push(0);
    assert_eq!(
        SegmentView::open(&bytes).unwrap_err(),
        SegmentError::InvalidFooterMagic
    );
}

fn refresh_directory_checksum(bytes: &mut [u8]) {
    let footer = bytes.len() - 16;
    let crc = checksum(&bytes[INDEX..footer]);
    bytes[footer + 8..footer + 12].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn rejects_corrupt_header_and_directory_digests() {
    for (offset, expected) in [
        (6, SegmentError::HeaderChecksumMismatch),
        (INDEX, SegmentError::DirectoryChecksumMismatch),
    ] {
        let mut bytes = image();
        bytes[offset] ^= 1;
        assert_eq!(SegmentView::open(&bytes).unwrap_err(), expected);
    }
}

#[test]
fn rejects_checked_directories_with_invalid_extents_or_metadata() {
    use blackbox_segment::directory::DirectoryError;

    for (field, value, expected) in [
        (
            24,
            67,
            SegmentError::Directory(DirectoryError::OverlappingExtents { offset: 68 }),
        ),
        (
            24,
            u32::MAX,
            SegmentError::Directory(DirectoryError::ExtentOverflow { offset: u32::MAX }),
        ),
        (28, 35, SegmentError::BlockRegionHasGaps),
        (0, 9, SegmentError::BlockMetadataMismatch { offset: 32 }),
        (4, 2, SegmentError::BlockMetadataMismatch { offset: 32 }),
    ] {
        let mut bytes = image();
        let start = INDEX + field;
        bytes[start..start + 4].copy_from_slice(&value.to_le_bytes());
        refresh_directory_checksum(&mut bytes);
        assert_eq!(SegmentView::open(&bytes).unwrap_err(), expected);
    }
}

#[test]
fn rejects_checked_headers_with_inconsistent_counts_or_bounds() {
    for (field, replacement, expected) in [
        (
            24,
            3u32.to_le_bytes().to_vec(),
            SegmentError::BlockCountMismatch,
        ),
        (
            8,
            30i64.to_le_bytes().to_vec(),
            SegmentError::InvertedTimeBounds,
        ),
        (
            8,
            (-12i64).to_le_bytes().to_vec(),
            SegmentError::SegmentTimeBoundsMismatch,
        ),
    ] {
        let mut bytes = image();
        bytes[field..field + replacement.len()].copy_from_slice(&replacement);
        let crc = checksum(&bytes[..28]);
        bytes[28..32].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(SegmentView::open(&bytes).unwrap_err(), expected);
    }
}

#[test]
fn rejects_an_invalid_sample_stream_with_a_checked_block_digest() {
    let mut bytes = image();
    bytes[48..52].copy_from_slice(&63u32.to_le_bytes());
    let crc = checksum(&bytes[36..68]);
    bytes[32..36].copy_from_slice(&crc.to_le_bytes());
    assert!(matches!(
        SegmentView::open(&bytes),
        Err(SegmentError::Block {
            offset: 32,
            error: blackbox_segment::blocks::BlockError::InvalidSampleCount,
        })
    ));
}
