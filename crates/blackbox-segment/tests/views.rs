use blackbox_segment::{
    blocks::{encode_block, Sample, SeriesId},
    directory::DirectoryEntry,
    views::SegmentView,
};

fn checksum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0x82f6_3b78 & 0u32.wrapping_sub(crc & 1))
        })
    })
}

fn image() -> (Vec<u8>, usize) {
    let mut bytes = b"BSEG\x01\0\0\0".to_vec();
    bytes.extend([10i64, 20].into_iter().flat_map(i64::to_le_bytes));
    bytes.extend(2u32.to_le_bytes());
    bytes.extend(checksum(&bytes).to_le_bytes());
    let mut directory = Vec::new();
    for t_ns in [20, 10] {
        let series_id = SeriesId(1);
        let block = encode_block(series_id, &[Sample { t_ns, value: 1.0 }]).unwrap();
        directory.extend(
            DirectoryEntry {
                series_id,
                sample_count: 1,
                min_t_ns: t_ns,
                max_t_ns: t_ns,
                offset: bytes.len() as u32,
                len: block.len() as u32,
            }
            .to_bytes(),
        );
        bytes.extend(block);
    }
    let index = bytes.len();
    bytes.extend(&directory);
    bytes.extend((index as u64).to_le_bytes());
    bytes.extend(checksum(&directory).to_le_bytes());
    bytes.extend(b"GESB");
    (bytes, index)
}
#[test]
fn borrows_from_the_image() {
    let (bytes, _) = image();
    let view = SegmentView::open(&bytes).unwrap();
    let (entry, block) = view.cursor(SeriesId(1), 10, 10).next().unwrap();
    assert_eq!(block.as_ptr(), bytes[entry.offset as usize..].as_ptr());
}

#[test]
fn cursors_traverse_independently_and_borrow_whole_blocks() {
    let (bytes, index) = image();
    let view = SegmentView::open(&bytes).unwrap();
    let mut first = view.cursor(SeriesId(1), 10, 20);
    let mut second = view.cursor(SeriesId(1), 10, 20);
    for time in [10, 20] {
        let (entry, block) = first.next().unwrap();
        let (other_entry, other_block) = second.next().unwrap();
        assert_eq!(entry.min_t_ns, time);
        assert_eq!(entry, other_entry);
        assert_eq!(block.as_ptr(), other_block.as_ptr());
        assert_eq!(block.len(), entry.len as usize);
        let start = entry.offset as usize;
        let end = start + block.len();
        assert!(start >= 32 && end <= index);
        assert_eq!(block.as_ptr(), bytes[start..end].as_ptr());
        assert_eq!(view.cursor(SeriesId(1), time, time).count(), 1);
    }
    assert!(first.next().is_none());
    assert!(second.next().is_none());
    assert!(view.cursor(SeriesId(1), 20, 10).next().is_none());
    assert!(view.cursor(SeriesId(1), 11, 19).next().is_none());
    assert!(view.cursor(SeriesId(2), 10, 20).next().is_none());
}

#[test]
fn rejects_truncated_footers_and_invalid_index_offsets() {
    use blackbox_segment::views::SegmentError;

    let (original, _) = image();
    let footer = original.len() - 16;
    for end in footer..original.len() {
        assert!(SegmentView::open(&original[..end]).is_err());
    }
    for offset in [31, footer as u64 + 1, u64::MAX] {
        let mut bytes = original.clone();
        bytes[footer..footer + 8].copy_from_slice(&offset.to_le_bytes());
        assert_eq!(
            SegmentView::open(&bytes).unwrap_err(),
            SegmentError::InvalidDirectoryOffset
        );
    }
}

#[test]
fn rejects_forged_extents_with_a_valid_directory_checksum() {
    use blackbox_segment::{directory::DirectoryError, views::SegmentError};

    let (original, index) = image();
    let footer = original.len() - 16;
    let outside = (index - 1) as u32;
    for (offset, expected) in [
        (
            u32::MAX,
            DirectoryError::ExtentOverflow { offset: u32::MAX },
        ),
        (
            outside,
            DirectoryError::ExtentOutsideBlockRegion { offset: outside },
        ),
    ] {
        let mut bytes = original.clone();
        bytes[index + 24..index + 28].copy_from_slice(&offset.to_le_bytes());
        let crc = checksum(&bytes[index..footer]);
        bytes[footer + 8..footer + 12].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(
            SegmentView::open(&bytes).unwrap_err(),
            SegmentError::Directory(expected)
        );
    }
}
