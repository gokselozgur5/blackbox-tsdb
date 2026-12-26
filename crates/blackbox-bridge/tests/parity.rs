use blackbox_bridge::mcapin::import_mcap;
use blackbox_bridge::mcapout::{export_mcap, McapChannel};
use blackbox_engine::{engine::Engine, head::Head};
use blackbox_wal::{AppendIo, RepairIo, SeriesCatalog, WalAppender, WalHeader};
use std::collections::HashMap;
use std::io;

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

/// What a recording says, free of the channel numbers it used to say it.
#[derive(Debug, PartialEq, Eq)]
struct Record {
    channel: String,
    tags: Tags,
    log_time: u64,
    bits: u64,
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

/// Records ordered by time, channel name and tags.
fn records(file: &[u8]) -> Result<Vec<Record>, ReadError> {
    let mut channels = HashMap::new();
    let mut out = Vec::new();
    for (opcode, at, body) in frames(file)? {
        let inside = |e: ReadError| ReadError(at + e.0);
        if opcode == 0x04 {
            let (id, name, tags) = channel_entry(body).map_err(inside)?;
            channels.insert(id, (name, tags));
        } else if opcode == 0x05 {
            let mut pos = 0;
            let mut field = |width| number(body, &mut pos, width).map_err(inside);
            let id = field(2)?;
            field(4)?;
            let log_time = field(8)?;
            field(8)?;
            let bits = field(8)?;
            if pos != body.len() {
                return Err(ReadError(at + pos));
            }
            let (channel, tags) = channels.get(&id).cloned().ok_or(ReadError(at))?;
            out.push(Record {
                channel,
                tags,
                log_time,
                bits,
            });
        }
    }
    sort(&mut out);
    Ok(out)
}

fn sort(records: &mut [Record]) {
    records
        .sort_by(|a, b| (a.log_time, &a.channel, &a.tags).cmp(&(b.log_time, &b.channel, &b.tags)));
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

fn message(out: &mut Vec<u8>, id: u16, log_time: u64, bits: u64) {
    let mut body = id.to_le_bytes().to_vec();
    body.extend(0u32.to_le_bytes());
    body.extend(log_time.to_le_bytes());
    body.extend(log_time.to_le_bytes());
    body.extend(bits.to_le_bytes());
    push_record(out, 0x05, &body);
}

/// Two channels, one message each at the same time, one a noncanonical NaN.
fn original() -> Vec<u8> {
    let mut file = MAGIC.to_vec();
    let mut header = Vec::new();
    push_text(&mut header, "");
    push_text(&mut header, "parity-test");
    push_record(&mut file, 0x01, &header);
    channel(&mut file, 7, "/imu", &[("unit", "g"), ("axis", "x")]);
    channel(&mut file, 9, "/odom", &[]);
    message(&mut file, 7, 100, 1.5f64.to_bits());
    message(&mut file, 9, 100, 0x7ff8_0000_0000_0001);
    push_record(&mut file, 0x0f, &0u32.to_le_bytes());
    push_record(&mut file, 0x02, &[0; 20]);
    file.extend(MAGIC);
    file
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
fn the_reader_names_every_logical_record() {
    let read = records(&original()).unwrap();
    assert_eq!(read[0].channel, "/imu");
    let tags = [("axis", "x"), ("unit", "g")].map(|(k, v)| (k.to_owned(), v.to_owned()));
    assert_eq!(read[0].tags, tags);
    assert_eq!((read[0].log_time, read[0].bits), (100, 1.5f64.to_bits()));
    assert_eq!(read[1].channel, "/odom");
    assert_eq!(read[1].bits, 0x7ff8_0000_0000_0001);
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

/// The first position where two recordings disagree, described in full.
fn first_mismatch(expected: &[Record], actual: &[Record]) -> Option<String> {
    let index =
        (0..expected.len().max(actual.len())).find(|&i| expected.get(i) != actual.get(i))?;
    let show = |record: Option<&Record>| match record {
        Some(r) => format!(
            "time {} channel {} tags {:?} bits {:#018x}",
            r.log_time, r.channel, r.tags, r.bits
        ),
        None => "no record".to_owned(),
    };
    Some(format!(
        "index {index}: expected {}, found {}",
        show(expected.get(index)),
        show(actual.get(index))
    ))
}

struct Memory(Vec<u8>);

impl RepairIo for Memory {
    fn read_snapshot(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.0.clone())
    }
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.truncate(len as usize);
        Ok(())
    }
    fn sync(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl AppendIo for Memory {
    fn write_at_end(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
}

/// Import a recording into an empty store.
fn import(recording: &[u8]) -> (Engine, Vec<McapChannel>) {
    let mut catalog_io = Memory(Vec::new());
    let header = WalHeader {
        flags: 0,
        created_ns: 0,
    };
    let mut wal_io = Memory(header.encode().to_vec());
    let engine = Engine::new(Head::new(4, 8));
    let mut catalog = SeriesCatalog::open(&mut catalog_io).unwrap();
    let mut wal = WalAppender::open(&mut wal_io).unwrap();
    import_mcap(recording, &mut catalog, &engine, &mut wal).unwrap();
    let channels: Vec<McapChannel> = catalog
        .iter()
        .map(|(series, key)| McapChannel {
            key: key.clone(),
            series,
        })
        .collect();
    (engine, channels)
}

/// What the engine holds, in the same order as `records`.
fn held(engine: &Engine, channels: &[McapChannel]) -> Vec<Record> {
    let snapshot = engine.snapshot().unwrap();
    let mut out = Vec::new();
    for McapChannel { key, series } in channels {
        for sample in snapshot.scan(*series, i64::MIN, i64::MAX).unwrap() {
            let tags = key.tags().iter();
            let mut tags: Tags = tags.map(|(k, v)| (k.to_string(), v.to_string())).collect();
            tags.sort();
            out.push(Record {
                channel: key.name().to_owned(),
                tags,
                log_time: u64::try_from(sample.t_ns).unwrap(),
                bits: sample.value.to_bits(),
            });
        }
    }
    sort(&mut out);
    out
}

/// Import a recording into an empty store and export everything it holds.
///
/// The imported samples must match the recording before anything is exported.
fn round_trip(recording: &[u8]) -> Vec<u8> {
    let (engine, channels) = import(recording);
    let expected = records(recording).unwrap();
    let after_import = first_mismatch(&expected, &held(&engine, &channels));
    assert_eq!(after_import, None, "engine after import");
    let mut exported = Vec::new();
    export_mcap(&mut exported, &engine.snapshot().unwrap(), &channels).unwrap();
    exported
}

/// Compares channel name, tags, log time and payload bits.
///
/// Exported `publish_time` and message order across the file are out of scope.
/// Both readings are sorted before they are compared.
#[test]
fn a_round_trip_keeps_every_logical_record() {
    let original = original();
    let exported = round_trip(&original);
    assert_ne!(exported, original);
    let expected = records(&original).unwrap();
    assert_eq!(expected.len(), 2);
    assert_eq!(
        first_mismatch(&expected, &records(&exported).unwrap()),
        None
    );
}

#[test]
fn a_flipped_payload_bit_is_reported_with_its_record() {
    let original = original();
    let expected = records(&original).unwrap();
    let mut exported = round_trip(&original);
    let (_, at, body) = frames(&exported)
        .unwrap()
        .into_iter()
        .filter(|frame| frame.0 == 0x05)
        .nth(1)
        .unwrap();
    let low_byte = at + body.len() - 8;
    exported[low_byte] ^= 0x02;
    let report = first_mismatch(&expected, &records(&exported).unwrap());
    let wanted = "index 1: expected time 100 channel /odom tags [] bits 0x7ff8000000000001, \
                  found time 100 channel /odom tags [] bits 0x7ff8000000000003";
    assert_eq!(report.as_deref(), Some(wanted));
    let short = first_mismatch(&expected, &expected[..1]).unwrap();
    assert!(short.ends_with("found no record"), "{short}");
}

#[test]
fn an_imported_payload_keeps_its_bits_in_the_engine() {
    let mut file = MAGIC.to_vec();
    push_record(&mut file, 0x01, &[0; 8]);
    channel(&mut file, 7, "/imu", &[]);
    message(&mut file, 7, 7, 1.0f64.to_bits());
    push_record(&mut file, 0x0f, &0u32.to_le_bytes());
    push_record(&mut file, 0x02, &[0; 20]);
    file.extend(MAGIC);
    let read = records(&file).unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!((read[0].log_time, read[0].bits), (7, 0x3FF0_0000_0000_0000));
    let (engine, channels) = import(&file);
    let snapshot = engine.snapshot().unwrap();
    let held = snapshot.scan(channels[0].series, i64::MIN, i64::MAX);
    let held: Vec<(i64, u64)> = held
        .unwrap()
        .into_iter()
        .map(|sample| (sample.t_ns, sample.value.to_bits()))
        .collect();
    assert_eq!(held, [(7, read[0].bits)]);
}
