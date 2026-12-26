use std::io::{self, Write};

use blackbox_segment::footer::{SegmentError, SegmentView};

/// A failure to validate the segment or write its report.
#[derive(Debug)]
pub enum SegmentInspectError {
    InvalidSegment(SegmentError),
    Output(io::Error),
}

/// Report a validated segment and its blocks in series, minimum time, and offset order.
///
/// Timestamps are inclusive and byte spans are half-open, measured from the start
/// of the image. Digest status covers the header, directory, and every block.
/// Invalid images produce no report.
pub fn inspect_segment(bytes: &[u8], mut out: impl Write) -> Result<(), SegmentInspectError> {
    let view = SegmentView::open(bytes).map_err(SegmentInspectError::InvalidSegment)?;
    let header = view.header();
    writeln!(
        out,
        "segment flags={} min_t_ns={} max_t_ns={} blocks={} digest=verified",
        header.flags, header.min_t_ns, header.max_t_ns, header.block_count
    )
    .map_err(SegmentInspectError::Output)?;
    for (entry, _) in view.blocks() {
        let end = u64::from(entry.offset) + u64::from(entry.len);
        writeln!(
            out,
            "block series={} min_t_ns={} max_t_ns={} bytes={}..{end} samples={} digest=verified",
            entry.series_id.0, entry.min_t_ns, entry.max_t_ns, entry.offset, entry.sample_count
        )
        .map_err(SegmentInspectError::Output)?;
    }
    out.flush().map_err(SegmentInspectError::Output)?;
    Ok(())
}

/// Report validated segment metadata, blocks, or a stable error as newline-delimited JSON.
pub fn inspect_segment_json(bytes: &[u8], mut out: impl Write) -> Result<(), SegmentInspectError> {
    let view = match SegmentView::open(bytes) {
        Ok(view) => view,
        Err(error) => {
            writeln!(
                out,
                r#"{{"type":"error","code":"{}"}}"#,
                segment_error_code(&error)
            )
            .map_err(SegmentInspectError::Output)?;
            return Err(SegmentInspectError::InvalidSegment(error));
        }
    };
    let blackbox_segment::footer::SegmentHeader {
        flags,
        min_t_ns,
        max_t_ns,
        block_count,
    } = view.header();
    writeln!(
        out,
        r#"{{"type":"segment","flags":{flags},"min_t_ns":"{min_t_ns}","max_t_ns":"{max_t_ns}","blocks":{block_count},"digest":"verified"}}"#
    ).map_err(SegmentInspectError::Output)?;
    for (entry, _) in view.blocks() {
        let (series, min_t_ns, max_t_ns) = (entry.series_id.0, entry.min_t_ns, entry.max_t_ns);
        let (start, samples) = (entry.offset, entry.sample_count);
        let end = u64::from(start) + u64::from(entry.len);
        writeln!(
            out,
            r#"{{"type":"block","series":{series},"min_t_ns":"{min_t_ns}","max_t_ns":"{max_t_ns}","start":{start},"end":{end},"samples":{samples},"digest":"verified"}}"#
        ).map_err(SegmentInspectError::Output)?;
    }
    out.flush().map_err(SegmentInspectError::Output)?;
    Ok(())
}

fn segment_error_code(error: &SegmentError) -> &'static str {
    use SegmentError::*;
    match error {
        InvalidLength => "invalid-length",
        InvalidHeaderMagic => "invalid-header-magic",
        InvalidFooterMagic => "invalid-footer-magic",
        InvalidDirectoryOffset => "invalid-directory-offset",
        DirectoryChecksumMismatch => "directory-checksum-mismatch",
        UnsupportedVersion(_) => "unsupported-version",
        HeaderChecksumMismatch => "header-checksum-mismatch",
        InvertedTimeBounds => "inverted-time-bounds",
        BlockCountMismatch => "block-count-mismatch",
        BlockRegionHasGaps => "block-region-has-gaps",
        BlockMetadataMismatch { .. } => "block-metadata-mismatch",
        SegmentTimeBoundsMismatch => "segment-time-bounds-mismatch",
        Directory(_) => "invalid-directory",
        Block { .. } => "invalid-block",
    }
}
