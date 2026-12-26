//! Round trip parity, judged by a reader that shares no code with the bridge.

const MAGIC: &[u8] = b"\x89MCAP0\r\n";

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

/// Opcode, body offset and body of one record.
type Frame<'a> = (u8, usize, &'a [u8]);

/// Every record up to the footer.
fn frames(file: &[u8]) -> Result<Vec<Frame<'_>>, ReadError> {
    let mut pos = 0;
    if take(file, &mut pos, MAGIC.len())? != MAGIC {
        return Err(ReadError(0));
    }
    let mut out = Vec::new();
    loop {
        let start = pos;
        let opcode = number(file, &mut pos, 1).map_err(|_| ReadError(start))? as u8;
        let len = number(file, &mut pos, 8).map_err(|_| ReadError(start))?;
        let len = usize::try_from(len).map_err(|_| ReadError(start))?;
        let body_at = pos;
        let body = take(file, &mut pos, len).map_err(|_| ReadError(start))?;
        out.push((opcode, body_at, body));
        if opcode == 0x02 {
            break;
        }
    }
    if file.get(pos..) != Some(MAGIC) {
        return Err(ReadError(pos));
    }
    Ok(out)
}

#[test]
fn a_short_field_fails_with_its_offset() {
    let mut pos = 1;
    assert_eq!(number(&[9, 2, 1], &mut pos, 2), Ok(0x0102));
    assert_eq!(number(&[9, 2, 1], &mut pos, 2), Err(ReadError(3)));
}

#[test]
fn a_truncated_record_fails_with_its_offset() {
    let mut file = MAGIC.to_vec();
    file.extend([0x02, 20, 0, 0, 0, 0, 0, 0, 0]);
    file.extend([0; 20]);
    file.extend(MAGIC);
    assert_eq!(frames(&file).unwrap().len(), 1);
    for len in 8..37 {
        assert_eq!(frames(&file[..len]).unwrap_err(), ReadError(8), "{len}");
    }
    for len in 37..file.len() {
        assert_eq!(frames(&file[..len]).unwrap_err(), ReadError(37), "{len}");
    }
}
