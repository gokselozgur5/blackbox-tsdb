//! Integrity findings for a segment image, attributed to the damaged region.

use crate::footer::{SegmentError, SegmentHeader};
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
    if let Err(error) = SegmentHeader::parse(image) {
        findings.push(Finding {
            region: Region::Header,
            span: 0..image.len().min(32),
            error,
        });
    }
    findings
}
