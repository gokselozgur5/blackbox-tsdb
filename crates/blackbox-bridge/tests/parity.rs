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

fn text(bytes: &[u8], pos: &mut usize) -> Result<String, ReadError> {
    let at = *pos;
    let len = number(bytes, pos, 4)? as usize;
    let raw = take(bytes, pos, len)?;
    String::from_utf8(raw.to_vec()).map_err(|_| ReadError(at))
}

type Tags = Vec<(String, String)>;

/// Channel number, topic and sorted tags of a channel record.
fn channel_entry(body: &[u8]) -> Result<(u64, String, Tags), ReadError> {
    let mut pos = 0;
    let id = number(body, &mut pos, 2)?;
    number(body, &mut pos, 2)?;
    let name = text(body, &mut pos)?;
    text(body, &mut pos)?;
    let end = number(body, &mut pos, 4)? as usize + pos;
    let mut tags = Vec::new();
    while pos < end {
        let key = text(body, &mut pos)?;
        tags.push((key, text(body, &mut pos)?));
    }
    tags.sort();
    Ok((id, name, tags))
}

fn push_text(out: &mut Vec<u8>, text: &str) {
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(text.as_bytes());
}

fn push_record(out: &mut Vec<u8>, opcode: u8, body: &[u8]) {
    out.push(opcode);
    out.extend((body.len() as u64).to_le_bytes());
    out.extend(body);
}

fn channel(out: &mut Vec<u8>, id: u16, name: &str, tags: &[(&str, &str)]) {
    let mut meta = Vec::new();
    for (key, value) in tags {
        push_text(&mut meta, key);
        push_text(&mut meta, value);
    }
    let mut body = id.to_le_bytes().to_vec();
    body.extend(0u16.to_le_bytes());
    push_text(&mut body, name);
    push_text(&mut body, "raw");
    body.extend((meta.len() as u32).to_le_bytes());
    body.extend(meta);
    push_record(out, 0x04, &body);
}

#[test]
fn a_channel_record_yields_sorted_tags() {
    let mut file = Vec::new();
    channel(&mut file, 7, "/imu", &[("unit", "g"), ("axis", "x")]);
    let (id, name, tags) = channel_entry(&file[9..]).unwrap();
    assert_eq!((id, name.as_str()), (7, "/imu"));
    let sorted = [("axis", "x"), ("unit", "g")].map(|(k, v)| (k.to_owned(), v.to_owned()));
    assert_eq!(tags, sorted);
    assert!(channel_entry(&file[9..file.len() - 1]).is_err());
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
