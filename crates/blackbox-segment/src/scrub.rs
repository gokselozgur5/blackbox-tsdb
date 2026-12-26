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
}

/// One integrity failure and the bytes it affects.
#[derive(Debug, PartialEq, Eq)]
pub struct Finding {
    pub region: Region,
    pub span: Range<usize>,
    pub error: SegmentError,
}

/// Check a segment image and return every finding; an intact image has none.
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

/// Load the directory, or say whether it or the footer is damaged.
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
            let difference = (stored ^ crc32c(&image[start..end])).to_le_bytes();
            if misplaced {
                Err(footer(SegmentError::InvalidDirectoryOffset))
            } else if difference.iter().filter(|&&byte| byte != 0).count() == 1 {
                // Only the stored checksum is off, in a single byte.
                Err(footer(SegmentError::DirectoryChecksumMismatch))
            } else {
                Err(directory(start, SegmentError::DirectoryChecksumMismatch))
            }
        }
        Err(error) => Err(footer(error)),
    }
}
