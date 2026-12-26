use std::io::{self, Write};

use blackbox_wal::{
    decode_record, scan_recovery, MarkKind, RecoveryAction, SealMark, StorageError, WalFrame,
    WalHeader, WalRecord, WAL_HEADER_LEN,
};

/// A failure to write the report or validate the WAL.
#[derive(Debug)]
pub enum InspectError {
    Output(io::Error),
    InvalidWal(StorageError),
}

impl From<io::Error> for InspectError {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}

/// Reports header metadata, verified records, and tail status from a WAL snapshot.
///
/// An incomplete or corrupt WAL returns an error after reporting the verified prefix.
pub fn inspect_wal(bytes: &[u8], out: impl Write) -> Result<(), InspectError> {
    report_wal(bytes, out, false)
}

/// Report the same verified prefix and tail as newline-delimited JSON.
pub fn inspect_wal_json(bytes: &[u8], out: impl Write) -> Result<(), InspectError> {
    report_wal(bytes, out, true)
}

fn report_wal(bytes: &[u8], mut out: impl Write, json: bool) -> Result<(), InspectError> {
    let header = match WalHeader::decode(bytes) {
        Ok(header) => header,
        Err(error) => {
            write_tail(&mut out, json, "invalid-header", 0)?;
            return Err(InspectError::InvalidWal(error));
        }
    };
    let WalHeader { flags, created_ns } = header;
    if json {
        writeln!(
            out,
            r#"{{"type":"header","flags":{flags},"created_ns":"{created_ns}"}}"#
        )?;
    } else {
        writeln!(out, "header flags={flags} created_ns={created_ns}")?;
    }
    let mut offset = WAL_HEADER_LEN;
    while offset < bytes.len() {
        let (frame, len) = match WalFrame::decode(&bytes[offset..], offset as u64) {
            Ok(decoded) => decoded,
            Err(error) => {
                let tail = match scan_recovery(bytes).map(|scan| scan.action) {
                    Ok(RecoveryAction::TruncateIncompleteFrame) => "incomplete-frame",
                    Ok(RecoveryAction::TruncateChecksumMismatch) => "checksum-mismatch",
                    _ => "corrupt",
                };
                write_tail(&mut out, json, tail, offset)?;
                return Err(InspectError::InvalidWal(error));
            }
        };
        let (series, t_ns) = (frame.series.0, frame.t_ns);
        // Other payload sizes still print as records, so only a decoded mark is relabeled.
        if let Ok((WalRecord::Mark(mark), _)) = decode_record(&bytes[offset..], offset as u64) {
            write_mark(&mut out, json, &mark, offset, len)?;
        } else if json {
            writeln!(
                out,
                r#"{{"type":"record","offset":{offset},"series":{series},"t_ns":"{t_ns}","frame_bytes":{len}}}"#
            )?;
        } else {
            writeln!(
                out,
                "record offset={offset} series={series} t_ns={t_ns} frame_bytes={len}"
            )?;
        }
        offset += len;
    }
    write_tail(&mut out, json, "clean", offset)?;
    out.flush()?;
    Ok(())
}

fn write_mark(
    out: &mut impl Write,
    json: bool,
    mark: &SealMark,
    offset: usize,
    len: usize,
) -> io::Result<()> {
    let kind = match mark.kind() {
        MarkKind::Begin => "begin",
        MarkKind::Committed => "committed",
        MarkKind::Aborted => "aborted",
    };
    let (image_len, image_crc) = (mark.image_len(), mark.image_crc());
    if json {
        let name = json_escape(mark.name());
        writeln!(
            out,
            r#"{{"type":"mark","offset":{offset},"kind":"{kind}","image_len":"{image_len}","image_crc":{image_crc},"name":"{name}","frame_bytes":{len}}}"#
        )
    } else {
        // Escaping keeps a name with control characters on its own line.
        let name = mark.name().escape_debug();
        writeln!(
            out,
            "mark offset={offset} kind={kind} image_len={image_len} image_crc={image_crc} name={name} frame_bytes={len}"
        )
    }
}

fn json_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' | '\\' => escaped.extend(['\\', c]),
            '\0'..='\x1f' => escaped.push_str(&format!("\\u{:04x}", u32::from(c))),
            _ => escaped.push(c),
        }
    }
    escaped
}

fn write_tail(out: &mut impl Write, json: bool, status: &str, offset: usize) -> io::Result<()> {
    if json {
        writeln!(
            out,
            r#"{{"type":"tail","status":"{status}","offset":{offset}}}"#
        )
    } else {
        writeln!(out, "tail={status} offset={offset}")
    }
}
