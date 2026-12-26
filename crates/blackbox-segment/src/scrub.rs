//! Integrity findings for a segment image, attributed to the damaged region.

use crate::blocks::crc32c;
use crate::directory::{BlockDirectory, ENTRY_LEN};
use crate::footer::{
    block_bytes, read_directory, validate_entry, SegmentError, SegmentFooter, SegmentHeader,
};
use std::ops::Range;

/// The part of a segment image that a finding refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Header,
    Directory,
    Data,
    Footer,
    /// Directory or footer: the checksum difference does not tell them apart.
    Undetermined,
}

/// One integrity failure and the bytes it affects.
#[derive(Debug, PartialEq, Eq)]
pub struct Finding {
    pub region: Region,
    pub span: Range<usize>,
    pub error: SegmentError,
}

/// Check a segment image and return every finding; an intact image has none.
///
/// A directory checksum mismatch is attributed under the model of a single
/// damaged byte. It names the footer or the directory only when that model
/// allows exactly one of them, and is otherwise [`Region::Undetermined`], with
/// a span from the directory start to the end of the image.
///
/// Outside that model a [`Region::Footer`] finding does not rule out directory
/// damage. Two or more damaged directory bytes can give a difference that looks
/// like one damaged footer checksum byte and that no single directory byte
/// gives, and the checksum alone cannot separate the two. The image is still
/// reported as damaged, and no block is read.
pub fn scrub(image: &[u8]) -> Vec<Finding> {
    let mut findings = Vec::new();
    let header = SegmentHeader::parse(image).map_err(|error| {
        findings.push(Finding {
            region: Region::Header,
            span: 0..image.len().min(32),
            error,
        });
    });
    // The layout of an unknown version cannot be interpreted.
    let unknown = |finding: &Finding| matches!(finding.error, SegmentError::UnsupportedVersion(_));
    if image.len() < 32 || findings.iter().any(unknown) {
        return findings;
    }
    let header = header.ok();
    match check_index(image, header.map(|header| header.block_count)) {
        Ok(directory) => check_blocks(image, header, &directory, &mut findings),
        // No block is read unless the directory has been verified.
        Err(finding) => findings.push(finding),
    }
    findings
}

/// Check every indexed block, then the header bounds against the blocks.
fn check_blocks(
    image: &[u8],
    header: Option<SegmentHeader>,
    directory: &BlockDirectory,
    findings: &mut Vec<Finding>,
) {
    let mut entries: Vec<_> = directory.entries().iter().collect();
    entries.sort_unstable_by_key(|entry| entry.offset);
    let mut bounds = (i64::MAX, i64::MIN);
    let mut intact = true;
    for entry in entries {
        match validate_entry(entry, block_bytes(image, entry)) {
            Ok((_, times)) => bounds = (bounds.0.min(times.0), bounds.1.max(times.1)),
            Err(error) => {
                intact = false;
                let start = entry.offset as usize;
                findings.push(Finding {
                    region: Region::Data,
                    span: start..start + entry.len as usize,
                    error,
                });
            }
        }
    }
    let mismatch = |header: SegmentHeader| {
        header.block_count != 0 && bounds != (header.min_t_ns, header.max_t_ns)
    };
    if intact && header.is_some_and(mismatch) {
        findings.push(Finding {
            region: Region::Header,
            span: 0..32,
            error: SegmentError::SegmentTimeBoundsMismatch,
        });
    }
}

/// Say whether one damaged byte among `length` directory bytes can change the
/// CRC-32C by `difference`, which must be nonzero.
fn one_byte_explains(mut difference: u32, length: usize) -> bool {
    (0..length).any(|_| {
        // Undo the eight CRC steps of one byte. After as many rounds as the
        // distance of the damaged byte from the end, only its error remains.
        for _ in 0..8 {
            let bit = difference >> 31;
            difference = ((difference ^ (0x82f6_3b78 * bit)) << 1) | bit;
        }
        difference <= u32::from(u8::MAX)
    })
}

/// Load the directory, or say which of it and the footer is damaged, if known.
fn check_index(image: &[u8], count: Option<u32>) -> Result<BlockDirectory, Finding> {
    let end = image.len().saturating_sub(16).max(32);
    let footer = |error| Finding {
        region: Region::Footer,
        span: end..image.len(),
        error,
    };
    let directory = |start: usize, error| Finding {
        region: Region::Directory,
        span: start..end,
        error,
    };
    match SegmentFooter::parse(image) {
        Ok(parsed) => {
            let start = parsed.index_offset as usize;
            let held = ((end - start) / ENTRY_LEN) as u32;
            read_directory(image, count.unwrap_or(held)).map_err(|error| directory(start, error))
        }
        Err(SegmentError::DirectoryChecksumMismatch) => {
            // The parser has already checked that the offset is in range.
            let start = u64::from_le_bytes(image[end..end + 8].try_into().unwrap()) as usize;
            let length = (end - start) as u64;
            let misplaced = match count {
                Some(count) => length != u64::from(count) * ENTRY_LEN as u64,
                None => !length.is_multiple_of(ENTRY_LEN as u64),
            };
            let stored = u32::from_le_bytes(image[end + 8..end + 12].try_into().unwrap());
            if misplaced {
                return Err(footer(SegmentError::InvalidDirectoryOffset));
            }
            let difference = stored ^ crc32c(&image[start..end]);
            // A damaged footer checksum changes only the bytes that were hit.
            let bytes = difference.to_le_bytes();
            let one_in_footer = bytes.iter().filter(|&&byte| byte != 0).count() == 1;
            let one_in_directory = one_byte_explains(difference, end - start);
            let mismatch = SegmentError::DirectoryChecksumMismatch;
            Err(match (one_in_footer, one_in_directory) {
                (true, false) => footer(mismatch),
                (false, true) => directory(start, mismatch),
                _ => Finding {
                    region: Region::Undetermined,
                    span: start..image.len(),
                    error: mismatch,
                },
            })
        }
        Err(error) => Err(footer(error)),
    }
}
