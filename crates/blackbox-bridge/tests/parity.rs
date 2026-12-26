//! Round trip parity, judged by a reader that shares no code with the bridge.

/// Offset in the file of the first item that could not be read.
#[derive(Debug, PartialEq, Eq)]
struct ReadError(usize);

fn take<'a>(bytes: &'a [u8], pos: &mut usize, len: usize) -> Result<&'a [u8], ReadError> {
    let end = pos.checked_add(len).ok_or(ReadError(*pos))?;
    let slice = bytes.get(*pos..end).ok_or(ReadError(*pos))?;
    *pos = end;
    Ok(slice)
}

fn number(bytes: &[u8], pos: &mut usize, width: usize) -> Result<u64, ReadError> {
    let raw = take(bytes, pos, width)?;
    Ok(raw
        .iter()
        .rev()
        .fold(0, |all, &b| (all << 8) | u64::from(b)))
}

#[test]
fn a_short_field_fails_with_its_offset() {
    let mut pos = 1;
    assert_eq!(number(&[9, 2, 1], &mut pos, 2), Ok(0x0102));
    assert_eq!(number(&[9, 2, 1], &mut pos, 2), Err(ReadError(3)));
}
