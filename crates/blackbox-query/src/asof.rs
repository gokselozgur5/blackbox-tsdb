//! Backward ASOF alignment of a fast stream with a slow stream.

use blackbox_segment::blocks::Sample;

/// One left sample paired with the last eligible right sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AsofRow {
    pub left: Sample,
    pub right: Option<Sample>,
}
